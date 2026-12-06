// SPDX-License-Identifier: CC0-1.0

//! What the real-time metric endpoint reports: the metrics a request may ask for, the value each
//! of them has as far as the records this service holds account for it, and the page the report
//! is walked with.
//!
//! One concern of its own, so its own file. The parts both metric endpoints share are not copied
//! here: the contacts a filter admits, the dimensions a result is reported under and the page
//! token itself all live beside the historical endpoint ([`super::historical_metrics`]) and are
//! reached from there, so the two endpoints count one set of facts off one set of records.
//!
//! What is this endpoint's OWN:
//!
//! * the catalog of real-time metrics and the unit each one publishes
//!   ([`CURRENT_METRIC_DEFINITIONS`]), which is what a request's metric list is held to;
//! * what each metric measures ([`CurrentMetricBasis`]) — a contact waiting in a queue is
//!   recorded here, while everything an AGENT does with one is not, so a metric of agents or of
//!   their slots counts the none there are, and one that cannot be calculated at all from what is
//!   stored is reported as the null value the operation documents for it; and
//! * the order its results are reported in, which its own `SortCriteria` member chooses.
//!
//! Reporting only: every result and every value is derived from what is already stored and from
//! the clock, so answering a request here changes nothing a later caller sees.

use std::collections::BTreeMap;
use std::time::SystemTime;

use sha2::{Digest, Sha256};

use crate::ops::types::{
    CurrentMetric, CurrentMetricData, CurrentMetricResult, CurrentMetricSortCriteria, Filters,
    InvalidParameterException,
};

use super::historical_metrics::{ContactFacts, DimensionGroup};
use super::InstanceRecord;

/// The member name a refusal of the metric list names, as the model spells it.
pub const CURRENT_METRICS_PARAMETER: &str = "CurrentMetrics";

/// The member name a refusal of the sort order names, as the model spells it.
pub const SORT_CRITERIA_PARAMETER: &str = "SortCriteria";

/// The page size the real-time endpoint uses when the caller sends no `MaxResults`: the modelled
/// maximum of its page-size member (`MaxResult100`, range 1..100), as
/// [`super::LIST_INSTANCES_DEFAULT_PAGE_SIZE`] explains for the listings beside it, so an
/// unpaginated caller sees as much as one page can legally hold.
pub const GET_CURRENT_METRIC_DATA_DEFAULT_PAGE_SIZE: usize = 100;

/// How many entries of a request's metric list may reference a metric by `MetricId`, from the
/// list's own documentation: "If using MetricId, the limit is 10 MetricId per request"
/// (`smithy_query(query="doc",shape="GetCurrentMetricDataRequest",member="CurrentMetrics")`).
pub const CURRENT_METRIC_IDS_PER_REQUEST_MAXIMUM: usize = 10;

/// How many metric entries one real-time report reports.
///
/// The EMULATOR's own bound on the work and the answer one request can drive, not a claim about
/// any AWS limit, for the reason [`super::HISTORICAL_METRICS_PER_REQUEST_MAXIMUM`] states for the
/// historical endpoint: `com.amazonaws.connect#CurrentMetrics` carries no modelled `@length`
/// (`smithy_query(query="shape",shape="CurrentMetrics")`), and every result of a page reports
/// every metric asked for. It sits far above what the model's own vocabulary can ask for — 14
/// `CurrentMetricName` values.
pub const CURRENT_METRICS_PER_REQUEST_MAXIMUM: usize = 100;

/// What each `CurrentMetricName` publishes as the unit it is reported in: `(name, unit)`, from
/// the operation's own catalog of them
/// (`smithy_query(query="doc",shape="GetCurrentMetricDataRequest",member="CurrentMetrics")`,
/// which states a `Unit:` line per metric).
///
/// Every value of `com.amazonaws.connect#CurrentMetricName` is here
/// (`smithy_query(query="shape",shape="CurrentMetricName")` -> 14 values), so the catalog answers
/// for every metric the request boundary admits.
const CURRENT_METRIC_DEFINITIONS: [(&str, &str); 14] = [
    ("AGENTS_AFTER_CONTACT_WORK", UNIT_COUNT),
    ("AGENTS_AVAILABLE", UNIT_COUNT),
    ("AGENTS_ERROR", UNIT_COUNT),
    ("AGENTS_NON_PRODUCTIVE", UNIT_COUNT),
    ("AGENTS_ON_CALL", UNIT_COUNT),
    ("AGENTS_ON_CONTACT", UNIT_COUNT),
    ("AGENTS_ONLINE", UNIT_COUNT),
    ("AGENTS_STAFFED", UNIT_COUNT),
    ("CONTACTS_IN_QUEUE", UNIT_COUNT),
    ("CONTACTS_SCHEDULED", UNIT_COUNT),
    ("ESTIMATED_WAIT_TIME", UNIT_SECONDS),
    ("OLDEST_CONTACT_AGE", UNIT_SECONDS),
    ("SLOTS_ACTIVE", UNIT_COUNT),
    ("SLOTS_AVAILABLE", UNIT_COUNT),
];

/// The two `Unit` values the catalog above publishes, as the model's own enum spells them.
const UNIT_COUNT: &str = "COUNT";
/// See [`UNIT_COUNT`].
const UNIT_SECONDS: &str = "SECONDS";

/// The metric a report is ordered by when the request chooses none, and the order it is read in,
/// from `CurrentMetricSortCriteria`'s own documentation: "By default resources are sorted based
/// on `AGENTS_ONLINE`, `DESCENDING`."
pub const DEFAULT_SORT_BY_METRIC: &str = "AGENTS_ONLINE";
/// See [`DEFAULT_SORT_BY_METRIC`].
pub const SORT_ORDER_ASCENDING: &str = "ASCENDING";

/// The metrics a report cannot be ordered by, from the `SortCriteria` member's own documentation:
/// "Sorting on SLOTS_ACTIVE and SLOTS_AVAILABLE is not supported."
pub const UNSORTABLE_CURRENT_METRICS: &[&str] = &["SLOTS_ACTIVE", "SLOTS_AVAILABLE"];

/// The unit the metric `name` publishes, or `None` for a name the catalog above does not carry —
/// which the request boundary has already refused, since the catalog covers the whole of that
/// member's enum.
#[must_use]
fn current_metric_unit(name: &str) -> Option<&'static str> {
    CURRENT_METRIC_DEFINITIONS
        .iter()
        .find(|(metric, _)| *metric == name)
        .map(|(_, unit)| *unit)
}

/// How this endpoint judges the metric list a request carries, or `None` for a list it reports.
///
/// The rules, in this order, each answered under the modelled 400 its own class is
/// (`super::MetricRequestRefusal`): a list that arrived empty carries no metric to report, so it
/// is the invalid request the member it left unfilled makes; then the two counts the list is held
/// to — the entries referencing a metric by id against the limit that reference publishes
/// ([`CURRENT_METRIC_IDS_PER_REQUEST_MAXIMUM`]) and the whole list against the bound this
/// emulator counts up to — refused as the parameter they are by naming that member, so neither a
/// count nor any metric in the list is quoted back; and then each entry against what its own
/// metric publishes.
#[must_use]
pub fn current_metrics_refusal(metrics: &[CurrentMetric]) -> Option<super::MetricRequestRefusal> {
    if metrics.is_empty() {
        return Some(super::MetricRequestRefusal::Request(
            super::missing_required_parameter(CURRENT_METRICS_PARAMETER),
        ));
    }
    let by_id = metrics
        .iter()
        .filter(|metric| metric.metric_id.is_some())
        .count();
    if metrics.len() > CURRENT_METRICS_PER_REQUEST_MAXIMUM
        || by_id > CURRENT_METRIC_IDS_PER_REQUEST_MAXIMUM
    {
        return Some(super::MetricRequestRefusal::Parameter(
            super::invalid_parameter(CURRENT_METRICS_PARAMETER),
        ));
    }
    metrics
        .iter()
        .find_map(current_metric_refusal)
        .map(super::MetricRequestRefusal::Parameter)
}

/// How this endpoint judges ONE entry of the metric list, or `None` for one it reports.
///
/// Two rules the entry's own documentation publishes: an entry has to say WHICH metric it asks
/// for ("Specify the name or metricId, and unit for each metric"), and a metric named from the
/// model's own vocabulary is reported in the one unit its catalog entry publishes, so an entry
/// asking for another unit is refused in the sentence that states which unit to ask for
/// ([`super::metric_unit_mismatch`], the one both metric endpoints state for that cause). A
/// custom metric referenced by id publishes no unit of its own — "The Unit parameter is not
/// supported for custom metrics" — so its unit is not held to the catalog.
#[must_use]
fn current_metric_refusal(metric: &CurrentMetric) -> Option<InvalidParameterException> {
    let Some(name) = metric.name.as_deref() else {
        return metric
            .metric_id
            .is_none()
            .then(|| super::invalid_parameter(CURRENT_METRICS_PARAMETER));
    };
    let published = current_metric_unit(name)?;
    let asked = metric.unit.as_deref()?;
    (asked != published).then(|| super::metric_unit_mismatch(name, published))
}

/// How this endpoint judges the order a request asks its results in, or `None` for an order it
/// can report them in.
///
/// One rule, from the member's own documentation: "Sorting on SLOTS_ACTIVE and SLOTS_AVAILABLE is
/// not supported", so a criterion naming one of those metrics
/// ([`UNSORTABLE_CURRENT_METRICS`]) is the parameter the caller has to correct. The rejected
/// metric is not quoted back: the sentence names the member
/// ([`super::invalid_parameter`]), as every refusal of a parameter this service cannot act on
/// does.
#[must_use]
pub fn sort_criteria_refusal(
    criteria: Option<&[CurrentMetricSortCriteria]>,
) -> Option<InvalidParameterException> {
    criteria?
        .iter()
        .any(|criterion| {
            criterion
                .sort_by_metric
                .as_deref()
                .is_some_and(|metric| UNSORTABLE_CURRENT_METRICS.contains(&metric))
        })
        .then(|| super::invalid_parameter(SORT_CRITERIA_PARAMETER))
}

/// What one real-time metric request asks the report for: the scope it narrows to, the dimensions
/// it aggregates by, the metrics it wants, the order it wants them in, the page it is resuming
/// and the instant it is answered at.
///
/// One value, because every member of it shapes the same report and the token a page hands back
/// has to be checked against all of them (see [`current_metric_request_digest`]).
#[derive(Debug, Clone, Copy)]
pub struct CurrentMetricReportRequest<'request> {
    pub filters: &'request Filters,
    pub groupings: &'request [String],
    pub metrics: &'request [CurrentMetric],
    pub sort_criteria: &'request [CurrentMetricSortCriteria],
    /// The position a `NextToken` named, or `None` for the first page.
    pub cursor: Option<&'request str>,
    pub max_results: Option<i32>,
    pub now: SystemTime,
}

/// The digest of the parameters a request resuming from this report's token has to repeat, from
/// `GetCurrentMetricDataResponse$NextToken`: "Subsequent requests that use the token must use the
/// same request parameters as the request that generated the token."
///
/// Every parameter of the request but its own `NextToken` goes in, because every one of them
/// shapes the report the token names a position in. It is a digest rather than the parameters
/// themselves, so the token carries nothing a caller sent back to it.
#[must_use]
pub fn current_metric_request_digest(
    instance_id: &str,
    request: &CurrentMetricReportRequest<'_>,
) -> String {
    let CurrentMetricReportRequest {
        filters,
        groupings,
        metrics,
        sort_criteria,
        max_results,
        ..
    } = request;
    let mut canonical = format!("instance={instance_id}\n");
    for (member, values) in [
        ("queues", filters.queues.as_ref()),
        ("channels", filters.channels.as_ref()),
        ("routingProfiles", filters.routing_profiles.as_ref()),
        (
            "routingStepExpressions",
            filters.routing_step_expressions.as_ref(),
        ),
        ("agentStatuses", filters.agent_statuses.as_ref()),
        ("subtypes", filters.subtypes.as_ref()),
        (
            "validationTestTypes",
            filters.validation_test_types.as_ref(),
        ),
    ] {
        canonical.push_str(member);
        canonical.push('=');
        if let Some(values) = values {
            canonical.push_str(&values.join(","));
        }
        canonical.push('\n');
    }
    canonical.push_str("groupings=");
    canonical.push_str(&groupings.join(","));
    canonical.push('\n');
    for metric in *metrics {
        canonical.push_str("metric=");
        canonical.push_str(metric.name.as_deref().unwrap_or_default());
        canonical.push('|');
        canonical.push_str(metric.metric_id.as_deref().unwrap_or_default());
        canonical.push('|');
        canonical.push_str(metric.unit.as_deref().unwrap_or_default());
        canonical.push('\n');
    }
    for criterion in *sort_criteria {
        canonical.push_str("sort=");
        canonical.push_str(criterion.sort_by_metric.as_deref().unwrap_or_default());
        canonical.push('|');
        canonical.push_str(criterion.sort_order.as_deref().unwrap_or_default());
        canonical.push('\n');
    }
    canonical.push_str(&format!("maxResults={}\n", max_results.unwrap_or_default()));
    hex::encode(Sha256::digest(canonical.as_bytes()))
}

/// What a real-time metric measures, as far as the records this service holds account for it.
///
/// The names are the model's own (`CurrentMetricName`), and what each one reports is the metric's
/// own published definition read against what this service records: a contact waiting in a queue
/// is recorded, so the two metrics of waiting contacts are counted off those contacts, while no
/// operation of this service hands a contact to an agent, schedules one or seats one in a slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CurrentMetricBasis {
    /// `CONTACTS_IN_QUEUE` (COUNT): the contacts waiting in the queue right now.
    ContactsInQueue,
    /// `OLDEST_CONTACT_AGE` (SECONDS): how long the longest-waiting of them has been waiting.
    OldestContactAge,
    /// Every metric of AGENTS, of their SLOTS, and of contacts SCHEDULED for later (COUNT): no
    /// operation of this service staffs an agent, seats a contact in a slot or schedules one, so
    /// the count of them is the none there are — which is a count, not a missing value.
    Unstaffed,
    /// `ESTIMATED_WAIT_TIME` (SECONDS), and any metric referenced by `MetricId` rather than by
    /// name: there is nothing stored to calculate it from, which is the case the operation
    /// documents the null value for ("Metric value is null: The calculation cannot be performed
    /// due to divide by zero or insufficient data").
    Incalculable,
}

impl CurrentMetricBasis {
    /// What the metric `name` measures, or [`CurrentMetricBasis::Incalculable`] for an entry that
    /// named no metric of the model's own vocabulary.
    fn of(name: Option<&str>) -> Self {
        match name.unwrap_or_default() {
            "CONTACTS_IN_QUEUE" => Self::ContactsInQueue,
            "OLDEST_CONTACT_AGE" => Self::OldestContactAge,
            "ESTIMATED_WAIT_TIME" | "" => Self::Incalculable,
            other if current_metric_unit(other).is_some() => Self::Unstaffed,
            _ => Self::Incalculable,
        }
    }

    /// The value this basis reports over `waiting`, or `None` for one that cannot be calculated
    /// from what is stored, which this operation reports as a null value.
    ///
    /// `grouped` is whether the request aggregated by any dimension at all, because
    /// `OLDEST_CONTACT_AGE` publishes its own rule for that: "When you use groupings, Unit says
    /// SECONDS and the Value is returned in SECONDS. When you do not use groupings, Unit says
    /// SECONDS but the Value is returned in MILLISECONDS."
    fn value(self, waiting: WaitingContacts, grouped: bool) -> Option<f64> {
        match self {
            Self::ContactsInQueue => Some(waiting.in_queue),
            Self::OldestContactAge => Some(if grouped {
                waiting.oldest_age
            } else {
                waiting.oldest_age * MILLISECONDS_PER_SECOND
            }),
            Self::Unstaffed => Some(0.0),
            Self::Incalculable => None,
        }
    }

    /// The order a report sorted by this metric is read in: the value it reports for each result,
    /// so one key orders the rows whichever metric was chosen.
    fn rank(self, waiting: WaitingContacts) -> f64 {
        self.value(waiting, true).unwrap_or_default()
    }
}

/// The factor `OLDEST_CONTACT_AGE` is reported by when the request aggregated by nothing, from
/// the rule its own catalog entry publishes (see [`CurrentMetricBasis::value`]).
const MILLISECONDS_PER_SECOND: f64 = 1000.0;

/// What the contacts of ONE result account for right now: how many are waiting in the queue, and
/// how long the longest-waiting of them has been waiting.
///
/// Counted once per result and then read by every metric of it, so a request naming many metrics
/// costs no second pass over the contacts.
#[derive(Debug, Clone, Copy, Default)]
struct WaitingContacts {
    in_queue: f64,
    oldest_age: f64,
}

impl WaitingContacts {
    /// What `contacts` account for at `now`. Every contact here is one that is still waiting, so
    /// the count is their number and the age is the largest of theirs.
    fn of(contacts: &[ContactFacts], now: SystemTime) -> Self {
        Self {
            in_queue: contacts.len() as f64,
            oldest_age: contacts
                .iter()
                .map(|contact| contact.age_at(now))
                .fold(0.0f64, f64::max),
        }
    }
}

/// One page of a real-time metric report, as the store hands it over: what each result of the
/// page accounts for, the key the page was cut after while results remain beyond it, how many
/// results the whole report holds, and whether the request aggregated by any dimension.
///
/// The page is cut under the store's guard and REPORTED after it is released
/// ([`CurrentMetricReportPage::results`]), so one caller's report never holds the shared store
/// while its metrics are reported.
#[derive(Debug)]
pub struct CurrentMetricReportPage {
    reported: Vec<(DimensionGroup, WaitingContacts)>,
    cut_after: Option<String>,
    total: usize,
    grouped: bool,
}

impl CurrentMetricReportPage {
    /// The key this page was cut after, while results remain beyond it.
    #[must_use]
    pub fn cut_after(&self) -> Option<&str> {
        self.cut_after.as_deref()
    }

    /// How many results the whole report holds, which is what
    /// `GetCurrentMetricDataResponse$ApproximateTotalCount` reports: "The total count of the
    /// result, regardless of the current page size."
    #[must_use]
    pub fn approximate_total_count(&self) -> i64 {
        i64::try_from(self.total).unwrap_or(i64::MAX)
    }

    /// The modelled results of this page: one `CurrentMetricData` per requested metric inside
    /// each, carrying the metric exactly as the request named it and the value the contacts of
    /// that result account for — or no value at all for a metric that cannot be calculated from
    /// what is stored.
    #[must_use]
    pub fn results(&self, metrics: &[CurrentMetric]) -> Vec<CurrentMetricResult> {
        self.reported
            .iter()
            .map(|(group, waiting)| CurrentMetricResult {
                dimensions: group.dimensions(),
                collections: Some(
                    metrics
                        .iter()
                        .map(|metric| CurrentMetricData {
                            metric: Some(metric.clone()),
                            value: CurrentMetricBasis::of(metric.name.as_deref())
                                .value(*waiting, self.grouped),
                        })
                        .collect(),
                ),
            })
            .collect()
    }
}

impl InstanceRecord {
    /// One page of the real-time metric report `request` asks this instance for.
    ///
    /// A result stands for metric DATA rather than for a resource, as it does for the historical
    /// endpoint beside it ([`InstanceRecord::historical_metric_page`]): it exists because
    /// contacts waiting right now carry its dimension values, so a request about resources with
    /// nothing waiting reports an empty result list — which is the case the operation documents
    /// ("MetricResult list is empty: The request cannot find any data in the system").
    ///
    /// Reporting only: every result is derived from what is already stored and from the clock, so
    /// answering this changes nothing a later caller sees.
    #[must_use]
    pub fn current_metric_page(
        &self,
        request: &CurrentMetricReportRequest<'_>,
    ) -> CurrentMetricReportPage {
        let ordered = self.current_metric_results_by_key(request);
        let total = ordered.len();
        let (page, cut_after) = super::paginate(
            ordered,
            request.cursor,
            request.max_results,
            GET_CURRENT_METRIC_DATA_DEFAULT_PAGE_SIZE,
        );
        CurrentMetricReportPage {
            reported: page,
            cut_after: cut_after.as_deref().and_then(super::decode_page_token),
            total,
            grouped: !request.groupings.is_empty(),
        }
    }

    /// Every result this report holds, keyed by the key it pages by and so in the order the
    /// request asked for them in.
    ///
    /// The key carries the sort rank ahead of the dimension key, so the one key both orders the
    /// results and names a position in them: a page can then be cut and resumed by key whichever
    /// metric the request sorted by (`super::paginate`).
    fn current_metric_results_by_key(
        &self,
        request: &CurrentMetricReportRequest<'_>,
    ) -> Vec<(String, (DimensionGroup, WaitingContacts))> {
        let mut grouped: BTreeMap<String, (DimensionGroup, Vec<ContactFacts>)> = BTreeMap::new();
        let waiting = self
            .contacts_in_filter(request.filters)
            .into_iter()
            .filter(|contact| contact.waiting_at(request.now));
        for contact in waiting {
            let Some(group) = DimensionGroup::of(&contact, request.groupings) else {
                continue;
            };
            grouped
                .entry(group.key())
                .or_insert_with(|| (group, Vec::new()))
                .1
                .push(contact);
        }
        let order = SortOrder::of(request.sort_criteria);
        let mut ordered: Vec<(String, (DimensionGroup, WaitingContacts))> = grouped
            .into_iter()
            .map(|(key, (group, contacts))| {
                let waiting = WaitingContacts::of(&contacts, request.now);
                (order.key(waiting, &key), (group, waiting))
            })
            .collect();
        ordered.sort_by(|(left, _), (right, _)| left.cmp(right));
        ordered
    }
}

/// The order a report's results are read in: the metric they are ranked by and whether the
/// ranking ascends.
#[derive(Debug, Clone, Copy)]
struct SortOrder {
    by: CurrentMetricBasis,
    ascending: bool,
}

impl SortOrder {
    /// The order `criteria` asks for — its first entry, since the member admits one
    /// (`CurrentMetricSortCriteriaMaxOne`, length 0..1) — or the default the member publishes
    /// ([`DEFAULT_SORT_BY_METRIC`], descending) for a request that asked for none.
    fn of(criteria: &[CurrentMetricSortCriteria]) -> Self {
        let criterion = criteria.first();
        Self {
            by: CurrentMetricBasis::of(
                criterion
                    .and_then(|criterion| criterion.sort_by_metric.as_deref())
                    .or(Some(DEFAULT_SORT_BY_METRIC)),
            ),
            ascending: criterion
                .and_then(|criterion| criterion.sort_order.as_deref())
                .is_some_and(|order| order == SORT_ORDER_ASCENDING),
        }
    }

    /// The key a result of `waiting` under the dimension key `dimensions` pages and sorts by: the
    /// rank this order gives it, in a fixed-width form so byte order IS rank order, and then the
    /// dimension key, so results of equal rank keep one stable order of their own.
    fn key(self, waiting: WaitingContacts, dimensions: &str) -> String {
        let rank = self.by.rank(waiting);
        // The rank is scaled to whole units of a thousandth and clamped into the range the key
        // can hold, so a value that is negative, fractional or beyond that range still produces
        // a key of the one fixed width every row's key has.
        let scaled = (rank * RANK_SCALE).clamp(0.0, RANK_CEILING) as u64;
        let ranked = if self.ascending {
            scaled
        } else {
            u64::MAX - scaled
        };
        format!("{ranked:020}/{dimensions}")
    }
}

/// How a sort rank is turned into the fixed-width key above: the fraction of a unit it keeps, and
/// the largest value that key can hold.
const RANK_SCALE: f64 = 1000.0;
/// See [`RANK_SCALE`].
const RANK_CEILING: f64 = u64::MAX as f64;

#[cfg(test)]
mod tests {
    use super::*;

    /// Every metric of the model's own vocabulary publishes a unit, and an entry asking for
    /// another unit is refused in the sentence that states which unit to ask for.
    #[test]
    fn every_current_metric_publishes_the_unit_it_is_reported_in() {
        for name in crate::ops::types::CURRENT_METRIC_NAME_VALUES {
            let published = current_metric_unit(name)
                .unwrap_or_else(|| panic!("case {name:?}: the catalog publishes a unit"));
            let asked = CurrentMetric {
                name: Some((*name).to_string()),
                unit: Some(published.to_string()),
                ..CurrentMetric::default()
            };
            assert!(
                current_metrics_refusal(std::slice::from_ref(&asked)).is_none(),
                "case {name:?}: the published unit is reported, got a refusal"
            );

            let other = if published == UNIT_COUNT {
                UNIT_SECONDS
            } else {
                UNIT_COUNT
            };
            let mismatched = CurrentMetric {
                unit: Some(other.to_string()),
                ..asked
            };
            let refusal = current_metrics_refusal(std::slice::from_ref(&mismatched));
            let message = match refusal {
                Some(super::super::MetricRequestRefusal::Parameter(held)) => held.message,
                other => panic!("case {name:?}: expected the parameter class, got {other:?}"),
            };
            assert_eq!(
                message.as_deref(),
                super::super::metric_unit_mismatch(name, published)
                    .message
                    .as_deref(),
                "case {name:?}: expected the unit-mismatch sentence, got {message:?}"
            );
        }
    }

    /// The two metrics the member publishes as unsortable are refused, and every other one is an
    /// order this endpoint reports in.
    #[test]
    fn the_unsortable_metrics_are_the_two_the_member_names() {
        for name in crate::ops::types::CURRENT_METRIC_NAME_VALUES {
            let criteria = [CurrentMetricSortCriteria {
                sort_by_metric: Some((*name).to_string()),
                sort_order: None,
            }];
            let refused = sort_criteria_refusal(Some(&criteria)).is_some();
            assert_eq!(
                refused,
                UNSORTABLE_CURRENT_METRICS.contains(name),
                "case {name:?}: expected refused={}, got {refused}",
                UNSORTABLE_CURRENT_METRICS.contains(name)
            );
        }
        assert!(
            sort_criteria_refusal(None).is_none(),
            "case no sort criteria at all: expected no refusal"
        );
    }

    /// A key ranks descending by default and ascending when the request asks it to, and equal
    /// ranks keep the dimension key's own order.
    #[test]
    fn the_sort_key_orders_by_rank_then_by_dimension() {
        let waiting = |in_queue: f64| WaitingContacts {
            in_queue,
            oldest_age: 0.0,
        };
        let criteria = |order: Option<&str>| {
            [CurrentMetricSortCriteria {
                sort_by_metric: Some("CONTACTS_IN_QUEUE".to_string()),
                sort_order: order.map(str::to_string),
            }]
        };

        let descending = SortOrder::of(&criteria(None));
        assert!(
            descending.key(waiting(2.0), "QUEUE-1") < descending.key(waiting(1.0), "QUEUE-1"),
            "case descending: the larger value sorts first"
        );

        let ascending = SortOrder::of(&criteria(Some(SORT_ORDER_ASCENDING)));
        assert!(
            ascending.key(waiting(1.0), "QUEUE-1") < ascending.key(waiting(2.0), "QUEUE-1"),
            "case ascending: the smaller value sorts first"
        );
        assert!(
            ascending.key(waiting(1.0), "QUEUE-1") < ascending.key(waiting(1.0), "QUEUE-2"),
            "case equal ranks: the dimension key breaks the tie"
        );

        // A request that chooses no criteria at all ranks by the metric the member publishes,
        // which no record of this service accounts for, so every row ranks alike and the
        // dimension key alone orders them.
        let default = SortOrder::of(&[]);
        assert_eq!(
            default.key(waiting(2.0), "QUEUE-1"),
            default.key(waiting(1.0), "QUEUE-1"),
            "case the default order: every row ranks alike"
        );
    }

    /// What each metric reports over the same waiting contacts: the two that are recorded are
    /// counted off them, the staffing metrics count the none there are, and the one that cannot
    /// be calculated carries no value at all.
    #[test]
    fn each_metric_reports_what_the_records_account_for() {
        let waiting = WaitingContacts {
            in_queue: 3.0,
            oldest_age: 24.0,
        };
        let rows: [(&str, Option<f64>); 5] = [
            ("CONTACTS_IN_QUEUE", Some(3.0)),
            ("OLDEST_CONTACT_AGE", Some(24.0)),
            ("AGENTS_ONLINE", Some(0.0)),
            ("SLOTS_AVAILABLE", Some(0.0)),
            ("ESTIMATED_WAIT_TIME", None),
        ];
        for (name, expected) in rows {
            let reported = CurrentMetricBasis::of(Some(name)).value(waiting, true);
            assert_eq!(
                reported, expected,
                "case {name:?} grouped: expected {expected:?}, got {reported:?}"
            );
        }

        // Ungrouped, the oldest age is reported in milliseconds, which its own entry publishes.
        let ungrouped = CurrentMetricBasis::of(Some("OLDEST_CONTACT_AGE")).value(waiting, false);
        assert_eq!(
            ungrouped,
            Some(24_000.0),
            "case OLDEST_CONTACT_AGE ungrouped: expected milliseconds, got {ungrouped:?}"
        );
    }
}
