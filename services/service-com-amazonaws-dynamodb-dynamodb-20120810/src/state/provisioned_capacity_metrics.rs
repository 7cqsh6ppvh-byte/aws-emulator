// SPDX-License-Identifier: CC0-1.0

//! The capacity a table is CONFIGURED for, sampled into the CloudWatch series DynamoDB
//! publishes it under.
//!
//! # What the series are
//!
//! A table's capacity setting is not only a member of its description: Amazon DynamoDB reports
//! it as `AWS/DynamoDB` metrics of its own, so a client graphs the capacity a table HOLDS
//! beside the capacity its requests CONSUME ([`crate::state::consumed_capacity_metrics`]).
//! Those families are what every provisioned-versus-consumed ratio, every dashboard of a
//! table's headroom and every target-tracking policy that reads a table's capacity setting is
//! computed from.
//!
//! A capacity setting belongs to the capacity MODE the resource is in, so each mode reports
//! the setting it has and no other:
//!
//! * a resource that PROVISIONS capacity reports `ProvisionedReadCapacityUnits` and
//!   `ProvisionedWriteCapacityUnits` — "the number of provisioned read/write capacity units
//!   for a table or a global secondary index";
//! * a resource in the ON-DEMAND mode reports the maximum request units it is capped at,
//!   `OnDemandMaxReadRequestUnits` and `OnDemandMaxWriteRequestUnits` — "sets the maximum
//!   number of read and write units for the specified on-demand table" (the
//!   `OnDemandThroughput` doc) — for each half of the throughput a maximum IS set for.
//!
//! The two are disjoint, and each is reported exactly where its description reports the
//! setting ([`super::Table::reported_on_demand_throughput`]): "On-demand mode ... you don't
//! need to specify how much read and write throughput you expect" (`BillingMode`), so an
//! on-demand table provisions nothing and has no provisioned series, while a provisioned table
//! is capped by nothing and has no maximum-request-unit series. A client reads the documented
//! distinction between the two billing modes off exactly that: which dimension sets
//! `ListMetrics` holds for the table. An on-demand table nobody has capped carries no maximum
//! at all ([`super::OnDemandCeilings::describe`]), so it adds no series rather than one
//! reporting the value that REMOVES a maximum.
//!
//! WHICH series a figure belongs to follows the resource the capacity is configured FOR,
//! which is the same split the consumption families are published under:
//!
//! * the table's own setting goes under `{TableName}` alone — "the `TableName` dimension
//!   returns the `ProvisionedWriteCapacityUnits` for the table, but not for any global
//!   secondary indexes" — so an index's capacity is never folded into its table's series;
//! * each global secondary index's own setting goes under
//!   `{TableName, GlobalSecondaryIndexName}`: "to view `ProvisionedWriteCapacityUnits` for a
//!   global secondary index, you must specify both `TableName` and
//!   `GlobalSecondaryIndexName`";
//! * a local secondary index has no capacity of its own ("local secondary indexes consume
//!   provisioned throughput capacity as part of the table with which they are associated"),
//!   so it adds no series and no figure.
//!
//! The dimension sets are built by the one function that states that rule
//! ([`crate::state::consumed_capacity_metrics::Series::dimensions`]), so the two families of
//! a table cannot be published under different dimensions.
//!
//! # When a sample is taken
//!
//! A capacity setting is a LEVEL rather than a count, so what is published is a sample of the
//! figure in force, taken on a schedule rather than per request: one observation per series
//! every [`SAMPLE_INTERVAL`], which is the resolution a standard-resolution metric is held at.
//! A sample owed at an instant was owed whether or not anybody called, so it is materialised
//! by the seam every request of this service passes through ([`crate::service`]) — the same
//! place the consumption observations are published and the counters a metering interval has
//! made due are refreshed. Nothing is slept for, and a read of the METRICS never takes one:
//! CloudWatch's own readers see whatever the schedule has already made due.
//!
//! A sample is taken as soon as a figure DIFFERS from the one last published, so a capacity
//! change (an `UpdateTable`, a switch between the two billing modes, an index gaining or
//! losing its own capacity, a maximum set, moved or removed) is observable from the call that
//! made it rather than only at the end of the interval it fell in — the same compression this
//! emulator applies to every span it does not sleep through.
//!
//! Nothing here fails a request: a CloudWatch store this engine does not hold, or one at
//! capacity, drops the sample and the request is answered as it was.

use ::std::collections::HashMap;
use ::std::time::{Duration, SystemTime, UNIX_EPOCH};

use ::service_com_amazonaws_cloudwatch_graniteserviceversion20100801 as cloudwatch;

use super::consumed_capacity_metrics::Series;
use super::NO_ON_DEMAND_CEILING;

/// The namespace Amazon DynamoDB publishes a table's own metrics under.
const NAMESPACE: &str = "AWS/DynamoDB";

/// The metric that reports how many read capacity units a resource has provisioned.
const PROVISIONED_READ_CAPACITY_UNITS: &str = "ProvisionedReadCapacityUnits";

/// The metric that reports how many write capacity units it has provisioned.
const PROVISIONED_WRITE_CAPACITY_UNITS: &str = "ProvisionedWriteCapacityUnits";

/// The metric that reports the maximum read request units an ON-DEMAND resource is capped at
/// — "maximum number of read request units for the specified table"
/// (`OnDemandThroughput$MaxReadRequestUnits`).
const ON_DEMAND_MAX_READ_REQUEST_UNITS: &str = "OnDemandMaxReadRequestUnits";

/// The same for its write half (`OnDemandThroughput$MaxWriteRequestUnits`).
const ON_DEMAND_MAX_WRITE_REQUEST_UNITS: &str = "OnDemandMaxWriteRequestUnits";

/// The unit a capacity figure is published in: the `StandardUnit` value for a plain number of
/// things, which is what a number of capacity units is.
const COUNT_UNIT: &str = "Count";

/// The storage resolution a standard-resolution metric is published at, in seconds — which is
/// what `PutMetricData` stores for a publisher that names no `StorageResolution`.
const STANDARD_STORAGE_RESOLUTION_SECONDS: i32 = 60;

/// How often a series' level is sampled while the figure it carries does not change: one
/// observation per standard-resolution period ([`STANDARD_STORAGE_RESOLUTION_SECONDS`]), so a
/// window of the series holds one sample of the level per period it covers rather than one per
/// request that happened to pass through.
pub const SAMPLE_INTERVAL: Duration = Duration::from_secs(60);

/// The capacity one series' resource is configured with, in the capacity mode it is in.
///
/// Each figure is absent where the resource has no setting of that kind: a provisioned
/// resource carries the provisioned pair and no maximum, an on-demand one carries a maximum
/// for each half of the throughput it is capped in, and a resource with neither is no series
/// at all ([`configured_series`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Configured {
    /// The series the figures belong to: the table's own, or one global secondary index's.
    pub series: Series,
    /// Its `ReadCapacityUnits`, for a resource that provisions capacity.
    pub read_capacity_units: Option<i64>,
    /// Its `WriteCapacityUnits`, for the same resource.
    pub write_capacity_units: Option<i64>,
    /// Its `MaxReadRequestUnits`, for an on-demand resource capped in reads.
    pub max_read_request_units: Option<i64>,
    /// Its `MaxWriteRequestUnits`, for an on-demand resource capped in writes.
    pub max_write_request_units: Option<i64>,
}

impl Configured {
    /// The metric each figure in force is reported under, and the figure.
    ///
    /// A setting the resource does not have yields nothing, so the series it would be reported
    /// in gains no datapoint and a read of it finds none.
    fn figures(&self) -> impl Iterator<Item = (&'static str, i64)> {
        [
            (PROVISIONED_READ_CAPACITY_UNITS, self.read_capacity_units),
            (PROVISIONED_WRITE_CAPACITY_UNITS, self.write_capacity_units),
            (
                ON_DEMAND_MAX_READ_REQUEST_UNITS,
                self.max_read_request_units,
            ),
            (
                ON_DEMAND_MAX_WRITE_REQUEST_UNITS,
                self.max_write_request_units,
            ),
        ]
        .into_iter()
        .filter_map(|(metric, units)| units.map(|units| (metric, units)))
    }

    /// Whether this resource has any capacity setting to report at all.
    fn reports_anything(&self) -> bool {
        self.figures().next().is_some()
    }
}

/// One sample of one series: the capacity in force on `table` at `at`.
#[derive(Debug, Clone)]
pub struct Sample {
    /// The table the series belongs to, which is its `TableName` dimension.
    pub table: String,
    /// The figures sampled, and the series they belong to.
    pub configured: Configured,
    /// The instant sampled, which is the instant the datapoints carry.
    pub at: SystemTime,
}

/// What this service has already published of each table's provisioned capacity.
///
/// One entry per table the store holds, keyed by its region and name — the scope a table name
/// resolves in — carrying the figures last sampled and when. That is the whole of what decides
/// whether a sample is due ([`Self::sample_due`]): a figure that has not changed is sampled
/// once per [`SAMPLE_INTERVAL`], and one that has changed is sampled at once.
#[derive(Debug, Default)]
pub struct Publisher {
    /// Keyed by `(region, table name)`.
    published: HashMap<(String, String), Published>,
}

/// The last sample taken of one table's series.
#[derive(Debug)]
struct Published {
    /// When it was taken.
    at: SystemTime,
    /// Every series of that table and the figures it carried, in the order
    /// [`configured_series`] states them.
    configured: Vec<Configured>,
}

impl Publisher {
    /// Take the samples the schedule has already made due at `now`, over the tables `regions`
    /// holds, and record them as published.
    ///
    /// A table is sampled when nothing has been sampled of it yet, when its figures differ
    /// from the ones last sampled, or when [`SAMPLE_INTERVAL`] has elapsed since its last
    /// sample. A resource with no capacity setting of its own yields no sample at all —
    /// including one that has just left the capacity mode that gave it one, whose series
    /// simply stops gaining datapoints.
    ///
    /// The bookkeeping of a table this store no longer holds is dropped, so a deleted table
    /// leaves nothing behind.
    pub fn sample_due(
        &mut self,
        regions: &HashMap<String, HashMap<String, super::Table>>,
        now: SystemTime,
    ) -> Vec<Sample> {
        self.published.retain(|(region, name), _| {
            regions
                .get(region)
                .is_some_and(|tables| tables.contains_key(name))
        });
        let mut samples: Vec<Sample> = Vec::new();
        for (region, tables) in regions {
            for (name, table) in tables {
                let configured = configured_series(table);
                let key = (region.clone(), name.clone());
                let due = self.published.get(&key).is_none_or(|last| {
                    last.configured != configured
                        || now
                            .duration_since(last.at)
                            .is_ok_and(|age| age >= SAMPLE_INTERVAL)
                });
                if !due {
                    continue;
                }
                samples.extend(configured.iter().cloned().map(|figures| Sample {
                    table: name.clone(),
                    configured: figures,
                    at: now,
                }));
                self.published.insert(key, Published { at: now, configured });
            }
        }
        samples
    }
}

/// Every series one table publishes a capacity setting under, with the figures in force: the
/// table's own, and one per global secondary index that carries a setting of its own.
///
/// Which setting a resource carries is the one its own description reports
/// ([`super::Table::reported_on_demand_throughput`] for the on-demand maximum), so a resource
/// in neither position — an on-demand table nobody has capped, an index of one — adds no
/// series, which is what makes its dimension sets absent from `ListMetrics` rather than
/// present and zero.
fn configured_series(table: &super::Table) -> Vec<Configured> {
    let mut series: Vec<Configured> = Vec::new();
    let own = Configured {
        series: Series::Table,
        read_capacity_units: table
            .provisioned_throughput
            .as_ref()
            .map(|throughput| throughput.read_capacity_units),
        write_capacity_units: table
            .provisioned_throughput
            .as_ref()
            .map(|throughput| throughput.write_capacity_units),
        max_read_request_units: maximum_in_force(
            table.reported_on_demand_throughput().as_ref(),
            Half::Read,
        ),
        max_write_request_units: maximum_in_force(
            table.reported_on_demand_throughput().as_ref(),
            Half::Write,
        ),
    };
    if own.reports_anything() {
        series.push(own);
    }
    for index in &table.global_secondary_indexes {
        let reported = table.reported_index_on_demand_throughput(index);
        let configured = Configured {
            series: Series::GlobalSecondaryIndex(index.name.clone()),
            read_capacity_units: index
                .provisioned_throughput
                .as_ref()
                .map(|throughput| throughput.read_capacity_units),
            write_capacity_units: index
                .provisioned_throughput
                .as_ref()
                .map(|throughput| throughput.write_capacity_units),
            max_read_request_units: maximum_in_force(reported.as_ref(), Half::Read),
            max_write_request_units: maximum_in_force(reported.as_ref(), Half::Write),
        };
        if configured.reports_anything() {
            series.push(configured);
        }
    }
    series
}

/// Which half of the throughput a maximum caps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Half {
    /// Read request units.
    Read,
    /// Write request units.
    Write,
}

/// The maximum request units `reported` states for one half of the throughput, or `None` where
/// that half has no maximum.
///
/// A described `OnDemandThroughput` reports the half nobody capped as the value that REMOVES a
/// maximum ([`NO_ON_DEMAND_CEILING`], the one [`super::OnDemandCeilings::describe`] fills an
/// uncapped half with), which is no figure a series can carry: the two halves are independent
/// settings, so a table capped in writes alone publishes the write series and not the read
/// one.
fn maximum_in_force(
    reported: Option<&crate::ops::types::OnDemandThroughput>,
    half: Half,
) -> Option<i64> {
    let reported = reported?;
    let units = match half {
        Half::Read => reported.max_read_request_units,
        Half::Write => reported.max_write_request_units,
    };
    units.filter(|units| *units != NO_ON_DEMAND_CEILING)
}

impl super::ComAmazonawsDynamodbDynamodb20120810State {
    /// [`Publisher::sample_due`] over the tables this store holds.
    ///
    /// The store owns both halves — the tables the figures are read from and the record of
    /// what has been published — so the walk happens here, under the one lock, and the
    /// samples are published with it released ([`publish_due_capacity_settings`]).
    pub fn sample_due_capacity_settings(&mut self, now: SystemTime) -> Vec<Sample> {
        let Self {
            regions,
            provisioned_metrics,
            ..
        } = self;
        provisioned_metrics.sample_due(regions, now)
    }
}

/// Publish the capacity-setting samples the schedule has already made due, into the
/// CloudWatch series each resource's setting is reported under.
///
/// Call it with NO store lock held: this takes this service's lock to take the samples and
/// CloudWatch's to append them, one after the other. It is called from the one seam every
/// request of this service passes through ([`crate::service`]), so a capacity a call
/// established or changed is published as part of serving that call.
pub fn publish_due_capacity_settings<Eng: Send + Sync + 'static>(engine: &Eng) {
    let Some(state) = crate::state::service_state(engine) else {
        return;
    };
    let samples = {
        let mut store = state.lock();
        store.sample_due_capacity_settings(SystemTime::now())
    };
    if samples.is_empty() {
        return;
    }
    let Some(metrics) = cloudwatch::state::service_state(engine) else {
        return;
    };
    let mut store = metrics.lock();
    for sample in samples {
        let dimensions = sample.configured.series.dimensions(&sample.table);
        let timestamp_secs = sample
            .at
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs_f64();
        for (metric_name, units) in sample.configured.figures() {
            // One observation of a level: the figure in force at this instant.
            let units = units as f64;
            let key = cloudwatch::state::MetricKey {
                namespace: NAMESPACE.to_string(),
                metric_name: metric_name.to_string(),
                dimensions: dimensions.clone(),
            };
            let datum = cloudwatch::state::StoredDatum {
                timestamp_secs,
                sample_count: 1.0,
                sum: units,
                minimum: units,
                maximum: units,
                unit: Some(COUNT_UNIT.to_string()),
                storage_resolution: STANDARD_STORAGE_RESOLUTION_SECONDS,
            };
            if store.append_datapoints(key, vec![datum]).is_err() {
                // The metric store holds no more series. The request itself was already
                // served, so nothing is failed for it; the dropped sample is reported where a
                // developer can see it.
                ::tracing::warn!(
                    table = %sample.table,
                    metric = %metric_name,
                    "the CloudWatch metric store is at capacity, so the capacity this table \
                     is configured for was not published"
                );
            }
        }
    }
}
