// SPDX-License-Identifier: CC0-1.0

//! ENHANCED MONITORING: the OS metric documents a DB instance publishes into CloudWatch Logs
//! while it is being monitored.
//!
//! `MonitoringInterval` is "the interval, in seconds, between points when Enhanced Monitoring
//! metrics are collected for the DB instance … Valid Values: 0 | 1 | 5 | 10 | 15 | 30 | 60",
//! and `MonitoringRoleArn` is "the ARN for the IAM role that permits RDS to send enhanced
//! monitoring metrics to Amazon CloudWatch Logs" — "if MonitoringInterval is set to a value
//! other than 0, then you must supply a MonitoringRoleArn value". So an instance that carries
//! BOTH is one Amazon RDS collects OS metrics for, and what it does with them is publish a
//! JSON document per collection into the [`OS_METRICS_LOG_GROUP`] log group, in a log stream
//! named after the instance's own `DbiResourceId` (Enhanced Monitoring, Amazon RDS User
//! Guide).
//!
//! No API operation of this service reports those metrics, so that log group is the ONE place
//! a client can read them: against an instance that publishes nothing, a dashboard, an
//! OS-level alarm or a capacity tool consuming Enhanced Monitoring sees an empty stream for
//! ever and cannot tell a monitored instance from an unmonitored one.
//!
//! # What one document carries
//!
//! Only what this service HOLDS about the instance, each member under the name Enhanced
//! Monitoring publishes it as: the engine it runs, the identifier and the resource id it is
//! published under, the instant the document was collected, how long its engine has been up,
//! and the hardware its DB instance class publishes (its vCPU count and its memory). The OS
//! counters of a real host — processor time, load averages, the disks, the network
//! interfaces, the process list — are measurements of a machine this emulator does not run,
//! so they are LEFT OUT rather than invented: a consumer reads the members that are facts of
//! this instance and finds nothing claiming to be a measurement.
//!
//! # The schedule
//!
//! One document every `MonitoringInterval` seconds, which is the period the caller asked to
//! be monitored at, counted on the emulator's own clock ([`::service_common::clock`]). Only
//! an instance that is AVAILABLE publishes: one still being created, one stopped and one on
//! its way out is not running a database to collect metrics from. An instance whose interval
//! is set back to 0 stops publishing, and one whose interval is restored resumes — the clock
//! reads the store on every wake-up, so it follows the instance's configuration rather than a
//! schedule fixed when it started.
//!
//! [`drive_enhanced_monitoring`] is what makes this observable with no further call: the
//! writes that bring an instance into being or change its monitoring publish whatever is
//! already due and start the one bounded in-process task that waits for the next document. A
//! consumer of the log group is not a caller of this service at all, so without a clock of
//! its own it would see a document only if somebody happened to call Amazon RDS again.
//! Nothing here is on a READ path.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::metric_publisher::{self, MAX_PUBLISH_WAIT, MIN_PUBLISH_WAIT};
use super::{ComAmazonawsRdsAmazonrdsv19State as RdsState, RegionalKey};

/// The CloudWatch Logs log group Amazon RDS publishes a DB instance's Enhanced Monitoring OS
/// metric documents into: "RDSOSMetrics", the group named in Enhanced Monitoring (Amazon RDS
/// User Guide), with one log stream per instance named after its `DbiResourceId`.
pub const OS_METRICS_LOG_GROUP: &str = "RDSOSMetrics";

/// The intervals `MonitoringInterval` publishes: "Valid Values: 0 | 1 | 5 | 10 | 15 | 30 |
/// 60", in seconds — the only periods Enhanced Monitoring collects OS metrics at, zero being
/// off.
pub const MONITORING_INTERVALS: [i32; 7] = [0, 1, 5, 10, 15, 30, 60];

/// Hold a `MonitoringInterval` to the values the member publishes
/// ([`MONITORING_INTERVALS`]): a period outside that list is one Enhanced Monitoring cannot
/// collect at, so it is refused before anything is stored rather than kept as an interval
/// nothing would ever publish at.
///
/// One rule for every operation that takes the member — the creates, the read replica, the
/// modifications and the restores — so no two of them accept a different set. The sentence is
/// the one Amazon RDS answers such a value with: the rule itself, listing the values it will
/// take, with no variable part — the value the request carried is not named in it.
pub fn check_monitoring_interval(seconds: i32) -> Result<(), String> {
    if MONITORING_INTERVALS.contains(&seconds) {
        return Ok(());
    }
    Err(format!(
        "Invalid monitoring interval, please enter a value in [{}]",
        MONITORING_INTERVALS
            .iter()
            .map(i32::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    ))
}

/// Where every monitored instance's schedule has got to, and the one in-process clock that
/// advances them.
///
/// Held on the store so the schedule is the store's own: an instance's place in it exists
/// while that instance is being monitored, and the clock is claimed once however many writes
/// drive it.
#[derive(Debug, Default)]
pub struct EnhancedMonitoringPublisher {
    /// When each monitored instance's next document is due, by its region and
    /// `DbiResourceId` — the instance's immutable id, so a rename cannot orphan a schedule or
    /// give one instance two.
    due_at: BTreeMap<RegionalKey, Instant>,
    /// The one in-process clock that advances them.
    clock: metric_publisher::PublisherClock,
}

/// Publish every OS metric document the clock has already made due, and start the one bounded
/// in-process task that waits for the next one.
///
/// Called by the writes that bring a DB instance into being or change its monitoring — never
/// by a read: every document this materialises is one the stored due instants had already
/// made due, so what a consumer of the log group sees does not depend on whether anybody
/// called.
///
/// Call it with NO state guard held: the publication reaches CloudWatch Logs' own ingest path
/// over the in-process transport, and this service's lock may not be held across it. With no
/// async runtime to spawn onto there is no clock and nothing is published — the router always
/// runs on one.
///
/// The wake-up loop below is [`metric_publisher::drive`]'s but for ONE thing: a pass of this
/// publisher AWAITS, so it cannot be that function's synchronous `fn(&Eng)` pass. Everything
/// the two can share is shared — the claim, the release and the task handle
/// ([`metric_publisher::claim`], [`metric_publisher::release`], [`metric_publisher::install`]),
/// the wake-up cap and both wait bounds.
pub fn drive_enhanced_monitoring<Eng: Send + Sync + 'static>(
    engine: &Arc<Eng>,
    callback: &::smithy_server_runtime::EmbeddedEmulator,
) {
    let Some(state) = super::service_state(&**engine) else {
        return;
    };
    let Ok(runtime) = ::tokio::runtime::Handle::try_current() else {
        return;
    };
    let Some(generation) = metric_publisher::claim(&mut state.lock().enhanced_monitoring.clock)
    else {
        return;
    };
    let waiting = Arc::downgrade(engine);
    let callback = callback.clone();
    let claimed = ::engine::ServiceState::clone(&state);
    let task = runtime.spawn(async move {
        for _ in 0..metric_publisher::MAX_CLOCK_WAKE_UPS {
            // The emulator this clock publishes for, for as long as it is still there: the
            // handle is WEAK and is upgraded per wake-up, so a clock cannot keep an emulator
            // nobody else holds alive, and it stands down with it.
            let Some(alive) = waiting.upgrade() else {
                break;
            };
            let read_at = ::service_common::clock::now(&*alive);
            let wait = {
                // Observing "nothing is owed" and standing down happen in ONE critical
                // section, which is what makes the hand-over race-free: a write holds this
                // same lock to store the instance BEFORE it tries to claim the clock, so
                // either this read sees it and the running clock keeps it, or the write's
                // claim finds the flag cleared and starts a clock of its own.
                let mut store = state.lock();
                match next_document_due_at(&store, read_at) {
                    Some(at) => at
                        .saturating_duration_since(read_at)
                        .clamp(MIN_PUBLISH_WAIT, MAX_PUBLISH_WAIT),
                    None => {
                        metric_publisher::release(
                            &mut store.enhanced_monitoring.clock,
                            generation,
                        );
                        return;
                    }
                }
            };
            drop(alive);
            // Every wake-up WAITS, even for a document already past its due instant: that is
            // what keeps a due document from costing a CPU-bound spin, and it hands the
            // runtime back in between.
            ::tokio::time::sleep(wait).await;
            let Some(alive) = waiting.upgrade() else {
                break;
            };
            publish_due_documents(&*alive, &callback).await;
        }
        // Only THIS clock's claim, so a clock started since keeps its own.
        metric_publisher::release(&mut state.lock().enhanced_monitoring.clock, generation);
    });
    metric_publisher::install(
        &mut claimed.lock().enhanced_monitoring.clock,
        generation,
        task,
    );
}

/// When this publisher next owes a document, as the emulator's clock stands at `now`, or
/// `None` when no instance of this store is being monitored and its clock may stand down.
fn next_document_due_at(store: &RdsState, now: Instant) -> Option<Instant> {
    let monitored = monitored_instances(store);
    let due = monitored
        .iter()
        .filter_map(|instance| store.enhanced_monitoring.due_at.get(&instance.key).copied())
        .min();
    // An instance that is PUBLISHING and has no place in the schedule yet owes its first
    // document AT ONCE — which is what the pass itself does with it
    // ([`due_documents`]) — so it is due NOW rather than nothing: a clock claimed by the write
    // that made such an instance monitored must not stand down before the first pass runs.
    let opening = monitored
        .iter()
        .any(|instance| {
            instance.publishing && !store.enhanced_monitoring.due_at.contains_key(&instance.key)
        })
        .then_some(now);
    // An instance that is not running a database yet collects nothing, and its first
    // document is owed the moment it is running again — which is the instant the status
    // transition this service ALREADY OWES it comes due, whatever stage of its life that is:
    // the bring-up of a new instance, the span a modification applies in, a reboot, a start.
    // Reading the owed transition rather than the instant the instance was FIRST ready is
    // what keeps a clock claimed by such a write alive until it can publish: an instance that
    // has been up for an hour and is applying a modification has its first-ready instant long
    // in the past, and standing down on that would leave its documents stopped for good. An
    // instance that is owed nothing at all — settled in a status that collects no metrics, or
    // on its way out — owes no document, so it must not hold the clock at its shortest wait.
    let coming_up = monitored
        .iter()
        .filter(|instance| !instance.publishing)
        .filter_map(|instance| instance.available_at)
        .min();
    [due, opening, coming_up].into_iter().flatten().min()
}

/// What one pass needs to know about one DB instance, read off the store before anything is
/// published: no document depends on the order the pass walks the store in.
#[derive(Debug)]
struct MonitoredInstance {
    /// The instance's schedule key: its region and its immutable `DbiResourceId`.
    key: RegionalKey,
    /// The `DBInstanceIdentifier` the instance is stored under, which is what the record its
    /// document is rendered from is read back by.
    identifier: String,
    /// Whether the instance is running a database to collect OS metrics from, and so
    /// publishing at all.
    publishing: bool,
    /// When the instance runs a database again, for one that is not publishing now: the due
    /// instant of the status transition this service owes it
    /// ([`metric_publisher::resumes_at`]).
    available_at: Option<Instant>,
    /// How far apart its documents are collected: the `MonitoringInterval` it carries.
    interval: Duration,
}

/// Every DB instance this store is MONITORING, with what one document of it needs.
///
/// An instance is monitored exactly while it carries both an interval other than zero and the
/// role Enhanced Monitoring publishes under; every other instance is left out, which is what
/// stops the publication when an interval is set back to 0.
///
/// Walks the instances of each region this store keeps records for, which the region's own
/// instance quota bounds, and reads nothing but the records.
fn monitored_instances(store: &RdsState) -> Vec<MonitoredInstance> {
    let mut monitored: Vec<MonitoredInstance> = Vec::new();
    for region in metric_publisher::regions(store) {
        for instance in store.instances_in(&region) {
            if instance.monitoring_interval <= 0 || instance.monitoring_role_arn.is_none() {
                continue;
            }
            let seconds = u64::try_from(instance.monitoring_interval).unwrap_or_default();
            monitored.push(MonitoredInstance {
                key: (region.clone(), instance.dbi_resource_id.clone()),
                identifier: instance.identifier.clone(),
                publishing: instance.status == super::DB_INSTANCE_STATUS_AVAILABLE,
                available_at: metric_publisher::resumes_at(instance.pending_status.as_ref()),
                interval: Duration::from_secs(seconds),
            });
        }
    }
    monitored
}

/// Publish the document every monitored instance that is due is collected as.
///
/// Two steps, so no store guard is held over the in-process hop the publication is: under
/// THIS service's guard, materialise the transitions the clock owes — so the statuses the pass
/// reads are the ones already due — and take the documents the due instances render; then,
/// with the guard released, deliver each into the log group through CloudWatch Logs' own
/// ingest path.
async fn publish_due_documents<Eng: Send + Sync + 'static>(
    engine: &Eng,
    callback: &::smithy_server_runtime::EmbeddedEmulator,
) {
    let Some(state) = super::service_state(engine) else {
        return;
    };
    let instant = ::service_common::clock::now(engine);
    let published = {
        let mut store = state.lock();
        for region in metric_publisher::regions(&store) {
            store.settle_due_transitions(&region);
        }
        let monitored = monitored_instances(&store);
        // WHICH instances are due is decided first, and only their documents are rendered:
        // a wake-up that publishes nothing serialises nothing.
        let due = due_collections(&mut store, &monitored, instant);
        due.into_iter()
            .filter_map(|(region, resource_id, identifier)| {
                let instance = store.db_instances.get(&(region.clone(), identifier))?;
                Some((region, resource_id, os_metrics_document(instance)))
            })
            .collect::<Vec<(String, String, String)>>()
    };
    for (region, stream, document) in published {
        ::service_common::cloudwatch_logs::delivered_over(
            callback,
            &region,
            OS_METRICS_LOG_GROUP,
            &stream,
            &[document],
        )
        .await;
    }
}

/// Take the collection every monitored instance that is due at `instant` owes, and schedule
/// each of those instances' next collection one interval later.
///
/// The schedule of an instance this store no longer monitors is dropped, so an instance whose
/// interval is set back to 0 and later restored starts a schedule again rather than owing
/// every document of the span it was not monitored in.
///
/// Answers `(region, log stream, DBInstanceIdentifier)` for each, the stream being the
/// instance's own `DbiResourceId` and the identifier what its document is then rendered from.
/// One collection per due instance, and a pass with no room left leaves the rest where they
/// are, so the next wake-up collects them intact
/// ([`metric_publisher::MAX_DATAPOINTS_PER_PASS`]).
fn due_collections(
    store: &mut RdsState,
    monitored: &[MonitoredInstance],
    instant: Instant,
) -> Vec<(String, String, String)> {
    store
        .enhanced_monitoring
        .due_at
        .retain(|key, _| monitored.iter().any(|instance| instance.key == *key));
    let mut published: Vec<(String, String, String)> = Vec::new();
    for instance in monitored {
        if published.len() >= metric_publisher::MAX_DATAPOINTS_PER_PASS {
            return published;
        }
        if !instance.publishing {
            // An instance that is not running a database collects nothing: the collection it
            // would have owed while it is out of service is not taken at all, and its next one
            // is owed the moment it is running again, which is the instant the transition this
            // service owes it comes due. Writing that instant into the schedule is what keeps
            // a clock from waking at its shortest wait over and over for a due instant already
            // past that the pass can do nothing with; an instance that is owed no transition
            // at all keeps no place in the schedule, so the clock may stand down until a write
            // puts the instance back into service.
            match instance.available_at {
                Some(resumes_at) => {
                    store
                        .enhanced_monitoring
                        .due_at
                        .insert(instance.key.clone(), resumes_at);
                }
                None => {
                    store.enhanced_monitoring.due_at.remove(&instance.key);
                }
            }
            continue;
        }
        // An instance that has just become monitored owes its first document AT ONCE, so the
        // pass that finds it available publishes it rather than waiting out an interval first.
        let due_at = store
            .enhanced_monitoring
            .due_at
            .entry(instance.key.clone())
            .or_insert(instant);
        if instant < *due_at {
            continue;
        }
        *due_at = instant
            .checked_add(instance.interval)
            .unwrap_or(instant);
        let (region, resource_id) = instance.key.clone();
        published.push((region, resource_id, instance.identifier.clone()));
    }
    published
}

/// ONE Enhanced Monitoring OS metric document of `instance`, as the group carries it: a JSON
/// object of what this service holds about the instance, under the member names Enhanced
/// Monitoring publishes.
///
/// `timestamp` is the instant the document was collected, in the ISO 8601 form Enhanced
/// Monitoring stamps one with — whole seconds, the resolution a collection is reported at;
/// `uptime` is how long the instance's engine has been running, written as the `HH:MM:SS` such
/// a document carries; `numVCPUs` and `memory.total` are the hardware of the instance's own DB
/// instance class, which the published hardware table gives
/// ([`crate::ops::describe_orderable_db_instance_options::class_vcpus`],
/// [`crate::ops::describe_orderable_db_instance_options::class_memory_bytes`]) — a class that
/// table says nothing about carries neither member rather than a figure invented for it.
fn os_metrics_document(instance: &super::DbInstanceRecord) -> String {
    let at = ::aws_smithy_types::DateTime::from_secs(super::now_as_wire_timestamp().secs());
    let mut document = ::serde_json::Map::new();
    document.insert(
        "engine".to_string(),
        ::serde_json::Value::String(document_engine(&instance.engine)),
    );
    document.insert(
        "instanceID".to_string(),
        ::serde_json::Value::String(instance.identifier.clone()),
    );
    document.insert(
        "instanceResourceID".to_string(),
        ::serde_json::Value::String(instance.dbi_resource_id.clone()),
    );
    document.insert(
        "timestamp".to_string(),
        ::serde_json::Value::String(
            at.fmt(::aws_smithy_types::date_time::Format::DateTime)
                .unwrap_or_else(|_| at.as_secs_f64().to_string()),
        ),
    );
    document.insert(
        "uptime".to_string(),
        ::serde_json::Value::String(uptime(instance, at)),
    );
    // "version — The version of the OS metrics' stream JSON format" (Enhanced Monitoring OS
    // metrics, Amazon RDS User Guide): the version of the FORMAT the document is written in,
    // which is a fact about the document rather than a measurement of anything.
    document.insert(
        "version".to_string(),
        ::serde_json::Value::from(OS_METRICS_FORMAT_VERSION),
    );
    if let Some(vcpus) =
        crate::ops::describe_orderable_db_instance_options::class_vcpus(&instance.db_instance_class)
    {
        document.insert("numVCPUs".to_string(), ::serde_json::Value::from(vcpus));
    }
    if let Some(bytes) = crate::ops::describe_orderable_db_instance_options::class_memory_bytes(
        &instance.db_instance_class,
    ) {
        // "total — the total amount of memory, in kilobytes", which is the unit the document's
        // own memory members are published in.
        let mut memory = ::serde_json::Map::new();
        memory.insert(
            "total".to_string(),
            ::serde_json::Value::from(bytes / BYTES_PER_KILOBYTE),
        );
        document.insert("memory".to_string(), ::serde_json::Value::Object(memory));
    }
    ::serde_json::Value::Object(document).to_string()
}

/// How long `instance`'s engine has been running at `at`, as `HH:MM:SS`: the form Enhanced
/// Monitoring's own `uptime` member carries. An engine that reports a start instant later than
/// `at` — a clock an operator moved back — has been up no time at all rather than a negative
/// span.
fn uptime(instance: &super::DbInstanceRecord, at: ::aws_smithy_types::DateTime) -> String {
    let seconds = (at.as_secs_f64() - instance.engine_started_at.as_secs_f64()).max(0.0) as u64;
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3_600,
        (seconds % 3_600) / 60,
        seconds % 60
    )
}

/// The kilobyte the document's memory members are published in.
const BYTES_PER_KILOBYTE: u64 = 1024;

/// `engine`, as an OS metric document names "the database engine for the DB instance": the
/// engine's FAMILY in upper case — `MYSQL`, `POSTGRES`, `MARIADB`, `ORACLE`, `SQLSERVER`,
/// `AURORA` — which is the form the documents Amazon RDS publishes carry, not the lower-case
/// `Engine` value a create names the engine by.
///
/// The family is the value up to its first hyphen, which is what distinguishes an engine's
/// EDITION (`oracle-ee`, `sqlserver-ex`) and an Aurora engine's dialect (`aurora-mysql`) from
/// the family itself; an RDS Custom engine carries its `custom-` prefix in front of that
/// family, so the prefix is read off first.
fn document_engine(engine: &str) -> String {
    engine
        .strip_prefix(CUSTOM_ENGINE_PREFIX)
        .unwrap_or(engine)
        .split('-')
        .next()
        .unwrap_or(engine)
        .to_ascii_uppercase()
}

/// The prefix the `Engine` value of an RDS Custom engine carries in front of its family.
const CUSTOM_ENGINE_PREFIX: &str = "custom-";

/// The version of the OS metrics stream JSON format these documents are written in, which
/// every such document carries ("version — The version of the OS metrics' stream JSON
/// format", Enhanced Monitoring OS metrics, Amazon RDS User Guide; the documents Amazon RDS
/// publishes carry `1.00`).
const OS_METRICS_FORMAT_VERSION: f64 = 1.00;
