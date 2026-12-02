// SPDX-License-Identifier: CC0-1.0

//! The `AWS/ECS` RESERVATION series a CLUSTER publishes for the capacity its container
//! instances registered: [`METRIC_CPU_RESERVATION`] and [`METRIC_MEMORY_RESERVATION`].
//!
//! # The rule this module implements
//!
//! A cluster's reservation is how much of what its REGISTERED CONTAINER INSTANCES offer the
//! tasks placed on them have taken: the ECS developer guide's cluster reservation, the CPU
//! units (and the MiB) the cluster's tasks reserve over the CPU units (and the MiB) its
//! container instances registered, times a hundred ([`ClusterReservationReading`]). Both are
//! PERCENTAGES ([`PERCENT_UNIT`]) of a figure the cluster's own registrations report, and both
//! are dimensioned on exactly the thing they measure — the cluster, so
//! [`CLUSTER_DIMENSION`] alone is the whole series identity, which is what a cluster-wide
//! reservation dashboard and a cluster-wide alarm select.
//!
//! The two halves of each ratio are the ones a client can read off the cluster's container
//! instances itself, through the ONE reader of each:
//!
//! * what the tasks reserve is what those instances have ALLOCATED —
//!   [`ComAmazonawsEcsAmazonec2containerservicev20141113State::reserved_instance_resources`],
//!   the same reading `DescribeContainerInstances` reports the complement of as
//!   `remainingResources` — so a task that has not been PLACED on any instance of the cluster
//!   reserves nothing and raises neither series: the capacity it is still waiting for has not
//!   been taken from anybody;
//! * what the instances offer is `registeredResources`, "the amount of each resource that was
//!   available on the container instance when the container agent registered it"
//!   ([`registered_resource_amount`]), summed over the instances the cluster counts as
//!   registered ("this includes container instances in both `ACTIVE` and `DRAINING` status",
//!   `Cluster$registeredContainerInstancesCount`).
//!
//! A resource no registration of the cluster reported a figure for has no denominator to be a
//! percentage of, so that series is not published at all rather than published as zero or as
//! the whole of nothing — the same reading a placement is held to, where a resource nobody
//! reported holds nothing back ([`super::instance_capacity`]).
//!
//! What a task's STATUS decides here is only whether it has a host: a task is counted exactly
//! while it holds capacity of one of the cluster's container instances, which is the reading
//! `remainingResources` publishes and the one a placement is made against, so the reservation a
//! cluster reports and the remainder its hosts report can never disagree. A task Amazon ECS has
//! accepted and not placed — the one parked waiting for a capacity provider to acquire capacity
//! ([`TaskRecord::is_awaiting_placement`]) — holds none of any host and is counted by neither
//! series, however long it waits; a task that HAS a host has allocated that host's capacity from
//! the instant the placement was made, whatever stage of coming up it is at, because that is
//! what the host has left for the next task.
//!
//! # When a datapoint is published
//!
//! Only for a cluster that HOLDS registered container instances: the metrics measure that
//! capacity, so a cluster with none — a cluster running Fargate tasks above all, whose tasks
//! run on capacity AWS owns and which no registration of the cluster reports — is measured by
//! nothing and publishes nothing, which is what tells the two kinds of cluster apart. The
//! series is the base namespace's and has nothing to do with the `containerInsights` setting:
//! that setting decides whether the cluster publishes the Container Insights namespace beside
//! this one ([`super::container_insights`]).
//!
//! A cluster's datapoints each report ONE WHOLE MINUTE — the cadence Amazon ECS reports a
//! cluster reservation at and the finest period an alarm over a regular-resolution metric can
//! be evaluated at — so the periods are the whole minutes of the clock and each datapoint
//! carries the start of the minute it reports ([`ClusterReservationSeries`]). The reading of a
//! minute is taken when that minute CLOSES, which is what makes the datapoint a report of the
//! period it is stamped in rather than of the instant the period opened: a cluster that places
//! a task part-way through a minute publishes, for that minute, the reservation the placement
//! left. A series OPENS with [`METRIC_RUN_UP_PERIODS`] closed minutes already behind it, every
//! one of which the pass that opens it publishes at once: the real series has been running for
//! as long as the capacity has, so an alarm created straight after the capacity registered sees
//! as many closed periods of data as its `EvaluationPeriods` asks for instead of waiting
//! minutes for them. That run-up is the emulator's own and changes the SCHEDULE alone.
//!
//! The collection is the CLOCK's: it is driven from the same pass that materialises a task's
//! own placement ([`settle_cluster_reservation`], run by the clock pass and by the clock pump
//! behind it), one pass publishes every minute the series still owes, and a series that owes a
//! minute that has CLOSED keeps that pump awake until it has caught up
//! ([`ComAmazonawsEcsAmazonec2containerservicev20141113State::next_cluster_reservation_due_at`],
//! which says what the minute still OPEN is deliberately not held for). Nothing it publishes
//! depends on who called.
//!
//! The datapoints go into the CloudWatch emulator's OWN metric store — the same store
//! `PutMetricData` writes and `GetMetricStatistics` / `GetMetricData` / `ListMetrics` read —
//! reached through the shared engine, so one metric has one home and the publishers cannot
//! drift (the Container Insights counts, the `AWS/ECS` utilization series and the
//! managed-scaling reservation beside it take the same path).
//!
//! LOCK ORDER: this service's store is read and its lock RELEASED before CloudWatch's is taken
//! — the same one-way order every other cross-store access in this crate keeps, which is what
//! makes a lock cycle between the stores unreachable.

use ::std::collections::BTreeMap;

use ::service_com_amazonaws_cloudwatch_graniteserviceversion20100801::state as cloudwatch;

use super::container_insights::epoch_seconds;
use super::*;

/// The percentage of the CPU units the cluster's container instances registered that the tasks
/// placed on them reserve (the ECS developer guide's cluster `CPUReservation`).
pub const METRIC_CPU_RESERVATION: &str = "CPUReservation";

/// The percentage of the MiB of memory they registered that those tasks reserve (cluster
/// `MemoryReservation`).
pub const METRIC_MEMORY_RESERVATION: &str = "MemoryReservation";

// The `StorageResolution` these datapoints are stored at, and how many closed minutes a series
// opens with, are the figures every series this crate publishes shares
// ([`super::service_utilization`]), so the three publishers cannot drift.

/// How many minutes ONE pass publishes for one cluster: enough to cover the run-up a series
/// opens with, and a bound on the work a clock that jumped forward can ask of one pass — the
/// minutes past it are owed to the next pass.
const MAX_CATCH_UP_PERIODS: usize = 2 * METRIC_RUN_UP_PERIODS as usize;

/// The start of the whole minute `at` falls in: the period a datapoint taken then reports.
///
/// The periods are the clock's own minutes, so one period's datapoint is the only one in the
/// one-minute window a reader of this series aggregates by.
fn minute_start(at: SystemTime) -> SystemTime {
    let since_epoch = at
        .duration_since(::std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let minute = PUBLISH_INTERVAL.as_secs().max(1);
    ::std::time::UNIX_EPOCH + Duration::from_secs(since_epoch - since_epoch % minute)
}

/// One cluster's place in its publish schedule: the period its next datapoint reports, and when
/// that datapoint comes due.
#[derive(Debug)]
pub struct ClusterReservationSeries {
    /// The start of the minute the next datapoint reports, which is also the time stamp it
    /// carries.
    period_start: SystemTime,
    /// The instant that datapoint comes due: the END of its period, so the reading reports the
    /// whole of the minute it is stamped in. Stored, never slept on.
    next_datapoint_at: SystemTime,
}

impl ClusterReservationSeries {
    /// A series OPENING at `now`, with [`METRIC_RUN_UP_PERIODS`] closed minutes behind it.
    fn opening(now: SystemTime) -> Self {
        let run_up = PUBLISH_INTERVAL.saturating_mul(METRIC_RUN_UP_PERIODS);
        let period_start = minute_start(now).checked_sub(run_up).unwrap_or(now);
        Self {
            period_start,
            // The first of those closed periods is due at once: the capacity has been carrying
            // the cluster's work for as long as it has been registered.
            next_datapoint_at: now,
        }
    }

    /// Take the time stamp of the datapoint that is due, and schedule the next one.
    ///
    /// The next datapoint reports the minute that follows and is due when THAT minute closes,
    /// which is what makes the schedule the clock's own: every minute that has already closed
    /// is due at once, so one pass drains a series' run-up, and the minute now open comes due
    /// at its own end whatever the pass did.
    fn advance(&mut self, now: SystemTime) -> SystemTime {
        let stamp = self.period_start;
        let next = stamp.checked_add(PUBLISH_INTERVAL).unwrap_or(stamp);
        self.period_start = next;
        self.next_datapoint_at = next.checked_add(PUBLISH_INTERVAL).unwrap_or(next);
        // A clock that stepped BACKWARDS would leave this series with a period whose close is
        // already behind the stamp it just published, which would make the loop that drains a
        // catch-up spin; the next datapoint is never owed sooner than one accelerated span
        // from now, which is what bounds it.
        let soonest = now.checked_add(ACCELERATED_PUBLISH_SPACING).unwrap_or(now);
        if self.next_datapoint_at < soonest && next > now {
            self.next_datapoint_at = soonest;
        }
        stamp
    }

    /// Whether the next datapoint of this series is due as of `now`.
    fn is_due(&self, now: SystemTime) -> bool {
        self.next_datapoint_at <= now
    }

    /// When that datapoint comes due: the END of the period it reports.
    fn next_datapoint_at(&self) -> SystemTime {
        self.next_datapoint_at
    }
}

/// What ONE of a cluster's reservation series is READ as: what the tasks placed on the
/// cluster's registered container instances reserve of one resource, over what those instances
/// registered of it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClusterReservationReading {
    /// The amount the placed tasks reserve.
    pub reserved: i64,
    /// The amount the cluster's registered container instances reported for the resource, and
    /// `None` when none of them reported a figure for it at all.
    pub registered: Option<i64>,
}

impl ClusterReservationReading {
    /// Take one more container instance's capacity into this reading: what the tasks on it
    /// reserve, and what its own registration reported of the resource.
    fn admit(&mut self, reserved: i64, registered: Option<i64>) {
        self.reserved = self.reserved.saturating_add(reserved.max(0));
        if let Some(registered) = registered {
            self.registered = Some(
                self.registered
                    .unwrap_or_default()
                    .saturating_add(registered.max(0)),
            );
        }
    }

    /// The percentage this reading publishes, and `None` for a resource the cluster's
    /// registrations reported no amount of: there is no percentage of a capacity nobody
    /// reported, so no datapoint is published for it.
    #[must_use]
    pub fn percentage(self) -> Option<f64> {
        let registered = self.registered.filter(|registered| *registered > 0)?;
        Some(self.reserved.max(0) as f64 * 100.0 / registered as f64)
    }
}

/// What ONE cluster's two reservation series read at one collection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClusterReservation {
    /// The CPU units, in the units Amazon ECS expresses CPU in.
    pub cpu: ClusterReservationReading,
    /// The memory, in MiB.
    pub memory: ClusterReservationReading,
}

impl ComAmazonawsEcsAmazonec2containerservicev20141113State {
    /// Every cluster this store is METERING a reservation for, with what its registered
    /// container instances offer and what the tasks placed on them reserve.
    ///
    /// A cluster that holds no registered container instance is absent: the metrics measure
    /// that capacity, and nothing here invents a reading for a cluster that has none.
    pub fn cluster_reservation_readings(&self) -> BTreeMap<String, ClusterReservation> {
        let mut readings: BTreeMap<String, ClusterReservation> = BTreeMap::new();
        for instance in self
            .container_instances
            .values()
            .filter(|instance| instance.is_registered())
        {
            let reserved = self.reserved_instance_resources(&instance.arn);
            let reading = readings.entry(instance.cluster_name.clone()).or_default();
            reading.cpu.admit(
                reserved.cpu,
                registered_resource_amount(instance, RESOURCE_CPU),
            );
            reading.memory.admit(
                reserved.memory,
                registered_resource_amount(instance, RESOURCE_MEMORY),
            );
        }
        readings
    }

    /// The reservation datapoints the clusters this store holds owe as of `now`, with each
    /// metered cluster's series advanced to its next datapoint.
    ///
    /// A cluster that is no longer metered has its series CLOSED, so a cluster whose capacity
    /// has gone publishes nothing more and one that registers capacity again opens a new
    /// series with its own run-up.
    fn due_cluster_reservations(
        &mut self,
        now: SystemTime,
    ) -> Vec<(cloudwatch::MetricKey, cloudwatch::StoredDatum)> {
        // Read before any series is advanced: the reading is taken off the whole store (the
        // cluster's registrations and the tasks placed on them), so it cannot be taken while
        // one series is held.
        let readings = self.cluster_reservation_readings();
        self.cluster_reservation
            .retain(|cluster_name, _| readings.contains_key(cluster_name));
        for cluster_name in readings.keys() {
            self.cluster_reservation
                .entry(cluster_name.clone())
                .or_insert_with(|| ClusterReservationSeries::opening(now));
        }
        let mut published = Vec::new();
        for (cluster_name, reservation) in readings {
            let Some(series) = self.cluster_reservation.get_mut(&cluster_name) else {
                continue;
            };
            // Every minute this series still owes is published by THIS pass, so a series opens
            // complete rather than one datapoint per pass. Bounded by
            // [`MAX_CATCH_UP_PERIODS`]: a clock that jumped forward owes more minutes than one
            // pass publishes, and the rest are owed to the next pass rather than to an
            // unbounded loop here.
            let mut stamps: Vec<SystemTime> = Vec::new();
            while series.is_due(now) && stamps.len() < MAX_CATCH_UP_PERIODS {
                stamps.push(series.advance(now));
            }
            if stamps.is_empty() {
                continue;
            }
            let dimensions: BTreeMap<String, String> =
                [(CLUSTER_DIMENSION.to_string(), cluster_name)]
                    .into_iter()
                    .collect();
            for stamp in stamps {
                let timestamp_secs = epoch_seconds(stamp);
                for (metric_name, reading) in [
                    (METRIC_CPU_RESERVATION, reservation.cpu),
                    (METRIC_MEMORY_RESERVATION, reservation.memory),
                ] {
                    let Some(sample) = reading.percentage() else {
                        continue;
                    };
                    published.push((
                        cloudwatch::MetricKey {
                            namespace: SERVICE_METRIC_NAMESPACE.to_string(),
                            metric_name: metric_name.to_string(),
                            dimensions: dimensions.clone(),
                        },
                        cloudwatch::StoredDatum {
                            timestamp_secs,
                            // One observation: this collection's own reading of the cluster.
                            sample_count: 1.0,
                            sum: sample,
                            minimum: sample,
                            maximum: sample,
                            unit: Some(PERCENT_UNIT.to_string()),
                            storage_resolution: METRIC_STORAGE_RESOLUTION_SECS,
                        },
                    ));
                }
            }
        }
        published
    }

    /// When the next datapoint any cluster reservation series this store is publishing is
    /// ALREADY DUE, if any — a minute that has CLOSED and has not been published yet.
    ///
    /// What keeps the clock pump awake until every series has caught up: the minutes a cluster
    /// owes are published whether or not anybody calls, and one pass publishes every one of
    /// them, so this is what holds the pump for the pass that does it and for the catch-up a
    /// clock that jumped forward leaves over.
    ///
    /// The minute still OPEN is deliberately NOT held for: the reading it carries is the one
    /// taken when it closes, and holding the whole store's clock pump for it would put every
    /// pass this store makes — every task transition, every scheduler step — on the pump's
    /// backstop cadence for as long as any cluster holds capacity, which is not what one series
    /// is owed. What it costs is nothing for a cluster whose records are not moving: its
    /// reservation is the same at every minute in between, so a catch-up publishes exactly what
    /// those minutes held. A cluster whose records ARE moving is one the clock is already being
    /// driven for, and its minutes are published as they close.
    pub(super) fn next_cluster_reservation_due_at(&self, now: SystemTime) -> Option<SystemTime> {
        self.cluster_reservation
            .values()
            .map(ClusterReservationSeries::next_datapoint_at)
            .filter(|due| *due <= now)
            .min()
    }
}

/// Publish the `AWS/ECS` cluster reservation datapoints the clock owes the clusters this store
/// holds — the ONE call the clock pass makes for it.
///
/// Called with NO guard of this store held: it takes this store's lock to read what is due (and
/// to advance the series it read), releases it, and only then writes the CloudWatch store — the
/// one-directional, guard-free discipline every other cross-store access in this crate follows,
/// which is what keeps a cycle between the stores unreachable.
///
/// Nothing is published on an engine that holds no metric store to reach: a datapoint has one
/// home, and this path never makes a second one.
pub fn settle_cluster_reservation<Eng: Send + Sync + 'static>(engine: &Eng, now: SystemTime) {
    let Some(state) = service_state(engine) else {
        return;
    };
    // The guard this statement takes is a TEMPORARY: it is released at the end of the
    // statement, so nothing below holds it.
    let published = state.lock().due_cluster_reservations(now);
    if published.is_empty() {
        return;
    }
    let Some(metrics) = cloudwatch::service_state(engine) else {
        return;
    };
    let mut store = metrics.lock();
    let mut written: Vec<cloudwatch::WrittenSeries> = Vec::with_capacity(published.len());
    for (key, datum) in published {
        let watched = key.clone();
        let unit = datum.unit().to_string();
        if store.append_datapoints(key, vec![datum]).is_err() {
            // The metric store holds no more series. The records the reading was taken off are
            // already stored, so nothing is failed for it; the dropped datapoint is reported
            // where a developer can see it.
            ::tracing::warn!(
                metric = watched.metric_name.as_str(),
                "the CloudWatch metric store is at capacity, so this cluster reservation \
                 datapoint was dropped"
            );
            continue;
        }
        written.push(cloudwatch::WrittenSeries {
            key: watched,
            units: vec![unit],
        });
    }
    // An alarm is evaluated FROM these datapoints, so storing a series it watches is what makes
    // its evaluation due — an alarm cannot tell a cluster's own metric from one a client
    // published.
    store.make_alarms_due(&written, epoch_seconds(now));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One row of the table below: what the cluster's instances registered of a resource, what
    /// the tasks placed on them reserve of it, and the percentage the series then reads.
    #[derive(Debug, Clone, Copy)]
    struct Case {
        case: &'static str,
        reserved: i64,
        registered: Option<i64>,
        expected: Option<f64>,
    }

    /// THE RATIO: what the placed tasks reserve over what the registered instances offer, times
    /// a hundred — and nothing at all for a resource no registration reported.
    #[test]
    fn the_reservation_is_the_reserved_capacity_over_the_registered_capacity() {
        let rows: &[Case] = &[
            Case {
                case: "capacity registered and nothing placed on it: none of it",
                reserved: 0,
                registered: Some(2048),
                expected: Some(0.0),
            },
            Case {
                case: "one task of 256 on an instance offering 1024",
                reserved: 256,
                registered: Some(1024),
                expected: Some(25.0),
            },
            Case {
                case: "a share that is not a round percentage",
                reserved: 256,
                registered: Some(3072),
                expected: Some(256.0 * 100.0 / 3072.0),
            },
            Case {
                case: "every unit the instances registered is reserved: the whole of it",
                reserved: 4096,
                registered: Some(4096),
                expected: Some(100.0),
            },
            Case {
                case: "the registrations reported no figure for the resource: no datapoint",
                reserved: 256,
                registered: None,
                expected: None,
            },
        ];
        for row in rows {
            let read = ClusterReservationReading {
                reserved: row.reserved,
                registered: row.registered,
            }
            .percentage();
            let case = row.case;
            let expected = row.expected;
            let matches = match (read, expected) {
                (Some(read), Some(expected)) => (read - expected).abs() < 1e-9,
                (None, None) => true,
                _ => false,
            };
            assert!(
                matches,
                "case {case:?}: expected the series to read {expected:?}, got {read:?}"
            );
        }
    }

    /// The reading SUMS the cluster's instances: each one's registration adds to the
    /// denominator and the tasks on it to the numerator, so the percentage is the cluster's
    /// and not one host's.
    #[test]
    fn the_reading_sums_every_registered_instance_of_the_cluster() {
        let mut reading = ClusterReservationReading::default();
        reading.admit(256, Some(1024));
        reading.admit(0, Some(1024));
        let read = reading.percentage();
        assert!(
            read.is_some_and(|read| (read - 12.5).abs() < 1e-9),
            "case \"two instances of 1024 holding one task of 256\": expected 12.5, got {read:?}"
        );
    }

    /// THE SCHEDULE: one datapoint per whole MINUTE of the clock, stamped at that minute's
    /// start, and a minute's datapoint due only once that minute has CLOSED — so a minute
    /// reports the reservation that stood at its close, and a reader aggregating by the minute
    /// finds exactly one observation in each.
    #[test]
    fn a_series_reports_one_whole_minute_at_a_time_once_that_minute_has_closed() {
        let minute = PUBLISH_INTERVAL;
        // An opening part-way through a minute, so the alignment is not the instant's own.
        let opened_at = ::std::time::UNIX_EPOCH + minute.saturating_mul(28_000) + Duration::from_secs(37);
        let mut series = ClusterReservationSeries::opening(opened_at);
        let now = opened_at;
        let mut stamps = Vec::new();
        // Every CLOSED minute of the run-up is due at the SAME instant, so one pass drains it.
        while series.is_due(now) {
            stamps.push(series.advance(now));
            assert!(
                stamps.len() <= MAX_CATCH_UP_PERIODS,
                "case \"the run-up\": expected the catch-up to drain inside its bound, got \
                 {} stamps",
                stamps.len()
            );
        }
        assert_eq!(
            stamps.len(),
            METRIC_RUN_UP_PERIODS as usize,
            "case \"the run-up\": expected one datapoint per closed minute behind the opening, \
             got {stamps:?}"
        );
        for (index, stamp) in stamps.iter().enumerate() {
            let expected = minute_start(opened_at)
                - minute.saturating_mul(
                    METRIC_RUN_UP_PERIODS - u32::try_from(index).unwrap_or_default(),
                );
            assert_eq!(
                *stamp, expected,
                "case \"run-up stamp {index}\": expected {expected:?}, got {stamp:?}"
            );
            assert_eq!(
                minute_start(*stamp),
                *stamp,
                "case \"run-up stamp {index}\": every stamp is a whole minute, got {stamp:?}"
            );
        }
        // ...and the minute the series opened IN is due only when that minute closes.
        let closes = minute_start(opened_at) + minute;
        assert_eq!(
            series.next_datapoint_at(),
            closes,
            "case \"the opening minute\": expected its datapoint due at {closes:?}, got {:?}",
            series.next_datapoint_at()
        );
        let stamp = series.advance(closes);
        assert_eq!(
            stamp,
            minute_start(opened_at),
            "case \"the opening minute\": expected the datapoint stamped at the minute's start, \
             got {stamp:?}"
        );
        assert_eq!(
            series.next_datapoint_at(),
            closes + minute,
            "case \"the minute after\": expected its datapoint due one minute later, got {:?}",
            series.next_datapoint_at()
        );
    }
}
