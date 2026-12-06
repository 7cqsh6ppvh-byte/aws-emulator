// SPDX-License-Identifier: CC0-1.0

//! What the historical metric endpoint REPORTS: the window one request may ask about, the
//! dimensions a result is reported under, how each metric's value is counted off the contacts
//! the instance holds, and the page token that report is walked with.
//!
//! One concern, so one file, re-exported so a handler reaches it through `crate::state` like
//! everything else here. The rules a metric request's own MEMBERS are held to stay in
//! [`super::metric_requests`], shared with the real-time endpoint; what is here belongs to the
//! historical report alone.
//!
//! Five rules make it up:
//!
//! * THE WINDOW ([`metric_window`]). Both bounds fall on a five-minute interval, the end is
//!   after the start, the range between them is no longer than 24 hours, and the start is no
//!   earlier than 24 hours before the call — each of them a clause the operation's own input
//!   members publish, and each refused in the sentence this endpoint states for THAT clause
//!   ([`METRIC_TIME_INTERVAL_MESSAGE`], [`METRIC_TIME_RANGE_MESSAGE`],
//!   [`TIME_RANGE_EXCEEDS_MESSAGE`], [`START_TIME_WITHIN_24_HOURS_MESSAGE`]).
//! * THE DIMENSIONS ([`InstanceRecord::historical_metric_page`]). One result per combination of
//!   dimension values the CONTACTS of the window carry for the request's groupings, narrowed by
//!   the request's filter: a result stands for metric DATA rather than for a resource, so a
//!   request about resources that saw no contact reports an empty result list rather than a
//!   result of zeroes per resource, and the report is bounded by the contacts the instance
//!   holds rather than by the resources the request names. With no grouping there is the one
//!   summary result of the whole scope the operation documents, carrying no dimensions.
//!
//!   The queue a contact is counted under is NARROWED to one per instance: this service records
//!   no routing decision on a contact, so every contact of an instance is reported in that
//!   instance's default queue ([`super::InstanceRecord::default_queue`]) — the queue AWS
//!   provisions a new instance with and its sample inbound flow transfers a contact to. An
//!   instance holding several queues still reports every contact under that one; recording the
//!   queue on the contact, once an operation of this service resolves a flow's routing, is what
//!   would widen it.
//! * THE VALUES ([`MetricBasis`]). What this service records about a contact is that it arrived
//!   and that it was disconnected, so the metrics counting arrivals and disconnections carry
//!   those counts and their waiting time; every metric that measures what an AGENT did with a
//!   contact has no record to count, because no operation of this service hands a contact to an
//!   agent, and is reported as zero.
//! * THE METRICS ([`metric_definition_refusal`]). Each metric is reported in the one unit and
//!   statistic its own catalog entry publishes, so a request asking for another is refused
//!   rather than answered in the unit it asked for.
//! * THE PAGE TOKEN ([`issue_metric_page_token`], [`metric_page_cursor`]). It carries when it
//!   was issued and a digest of the request that issued it, which are the two rules its own
//!   output member publishes: it expires five minutes after it is created, and a request
//!   resuming from it must carry the same parameters as the request that generated it.
//!
//! Every value is derived from what is already stored, so answering this report changes nothing
//! a later caller sees.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

use crate::ops::types::{
    Dimensions, Filters, HistoricalMetric, HistoricalMetricData, HistoricalMetricResult,
    InvalidParameterException, QueueReference,
};

use super::{ChatContactRecord, InstanceRecord};

/// The interval a historical window's bounds fall on, from the operation's own input members:
/// "The time must be specified using an interval of 5 minutes, such as 11:00, 11:05, 11:10"
/// (`GetMetricDataRequest$EndTime`) and "using a multiple of 5 minutes, such as 10:05, 10:10,
/// 10:15" (`$StartTime`).
pub const METRIC_WINDOW_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// How long a historical window may be, and how far back it may reach, from the same two
/// members: "The time range between the start and end time must be less than 24 hours" and
/// "The start time cannot be earlier than 24 hours before the time of the request. Historical
/// metrics are available only for 24 hours."
///
/// It bounds both the range and the reach from above INCLUSIVELY: a window of exactly this
/// length, and a start exactly this far back, are windows Amazon Connect reports over — which
/// is the span a caller asking for "the last 24 hours" sends — so only a longer range and an
/// older start are refused.
pub const METRIC_WINDOW_MAXIMUM: Duration = Duration::from_secs(24 * 60 * 60);

/// The sentence Amazon Connect states for a window bound that does not fall on the five-minute
/// interval its own member publishes.
///
/// Entirely fixed text, with no variable part: it names both bounds the rule holds and the
/// multiple they fall on, and quotes neither instant the request sent. Each of the window's
/// four rules — the interval, the order of the bounds, the length of the range and how far back
/// it reaches — has its own sentence, so which one a window broke is read off the words it is
/// refused in.
pub const METRIC_TIME_INTERVAL_MESSAGE: &str =
    "Time not valid. Values for StartTime and EndTime must be a multiple of 5, such 10:05 or \
     10:10.";

/// Connect's refusal for a window bound off the five-minute interval: the modelled
/// `InvalidParameterException` (HTTP 400) carrying [`METRIC_TIME_INTERVAL_MESSAGE`].
#[must_use]
pub fn metric_time_not_on_interval() -> InvalidParameterException {
    InvalidParameterException {
        message: Some(METRIC_TIME_INTERVAL_MESSAGE.to_string()),
    }
}

/// The sentence Amazon Connect states for a window whose end does not follow its start ("must
/// be later than the start time timestamp").
///
/// Entirely fixed text: it states the rule the two bounds broke together and quotes neither of
/// them. See [`METRIC_TIME_INTERVAL_MESSAGE`] for the other three sentences of the window.
pub const METRIC_TIME_RANGE_MESSAGE: &str =
    "Time range not valid. The EndTime must be after the StartTime and use a multiple of 5 \
     minutes.";

/// Connect's refusal for a window whose end does not follow its start: the modelled
/// `InvalidParameterException` (HTTP 400) carrying [`METRIC_TIME_RANGE_MESSAGE`].
#[must_use]
pub fn metric_time_range_not_valid() -> InvalidParameterException {
    InvalidParameterException {
        message: Some(METRIC_TIME_RANGE_MESSAGE.to_string()),
    }
}

/// The sentence Amazon Connect states for a window longer than the range its own rule admits
/// ("The time range between the start and end time must be less than 24 hours").
///
/// Entirely fixed text, with no variable part: it states the span the rule allows (`24Hours`,
/// as the service spells that span) and quotes neither bound the request sent nor the length it
/// asked for.
pub const TIME_RANGE_EXCEEDS_MESSAGE: &str = "The time range specified exceeds 24Hours hours.";

/// Connect's refusal for a window longer than its range admits: the modelled
/// `InvalidParameterException` (HTTP 400) carrying [`TIME_RANGE_EXCEEDS_MESSAGE`].
#[must_use]
pub fn time_range_exceeds_maximum() -> InvalidParameterException {
    InvalidParameterException {
        message: Some(TIME_RANGE_EXCEEDS_MESSAGE.to_string()),
    }
}

/// The sentence Amazon Connect states for a window that reaches further back than the start's
/// own rule admits ("The start time cannot be earlier than 24 hours before the time of the
/// request. Historical metrics are available only for 24 hours.").
///
/// Also entirely fixed text: it names the member whose rule the window broke and the span that
/// rule allows, and quotes neither the instant the request sent nor the one the call was made
/// at.
pub const START_TIME_WITHIN_24_HOURS_MESSAGE: &str =
    "StartTime must be within 24Hours of the current time";

/// Connect's refusal for a window reaching further back than the start admits: the modelled
/// `InvalidParameterException` (HTTP 400) carrying [`START_TIME_WITHIN_24_HOURS_MESSAGE`].
#[must_use]
pub fn start_time_outside_24_hours() -> InvalidParameterException {
    InvalidParameterException {
        message: Some(START_TIME_WITHIN_24_HOURS_MESSAGE.to_string()),
    }
}

/// How long after it was issued a page token may still be resumed from, from
/// `GetMetricDataResponse$NextToken`: "The token expires after 5 minutes from the time it is
/// created."
pub const METRIC_PAGE_TOKEN_TTL: Duration = Duration::from_secs(5 * 60);

/// The page size the historical endpoint uses when the caller sends no `MaxResults`: the
/// modelled maximum of its page-size member (`MaxResult100`, range 1..100), as
/// [`super::LIST_INSTANCES_DEFAULT_PAGE_SIZE`] explains for the listings beside it, so an
/// unpaginated caller sees as much as one page can legally hold.
pub const GET_METRIC_DATA_DEFAULT_PAGE_SIZE: usize = 100;

/// The member name a refusal of the page token names, as the model spells it.
pub const NEXT_TOKEN_PARAMETER: &str = "NextToken";

/// The member name a refusal of the metric list names, as the model spells it.
pub const HISTORICAL_METRICS_PARAMETER: &str = "HistoricalMetrics";

/// How many metric entries one historical report counts.
///
/// The EMULATOR's own bound on the work and the answer one request can drive, not a claim about
/// any AWS limit: `com.amazonaws.connect#HistoricalMetrics` carries no modelled `@length`
/// (`smithy_query(query="shape",shape="HistoricalMetrics")`), one page holds up to
/// [`GET_METRIC_DATA_DEFAULT_PAGE_SIZE`] results and every result reports every metric asked
/// for, so without a bound here the product of the two is whatever fits in a request body. It
/// sits far above what the model's own vocabulary can ask for — 25 `HistoricalMetricName`
/// values, of which `SERVICE_LEVEL` may be repeated up to 20 times with its own threshold
/// (`smithy_query(query="doc",shape="GetMetricDataRequest",member="HistoricalMetrics")`).
pub const HISTORICAL_METRICS_PER_REQUEST_MAXIMUM: usize = 100;

/// How this endpoint judges the metric list a request carries, or `None` for a list it reports.
///
/// Three rules, in this order, each answered under the modelled 400 its own class is
/// (`super::MetricRequestRefusal`): a list that arrived empty carries no metric to report, so
/// it is the invalid request the member it left unfilled makes
/// (`super::missing_required_parameter`); then the list's length against the bound this
/// emulator counts up to, refused as the parameter it is by naming that member
/// (`super::invalid_parameter`) so neither the length nor any metric in it is quoted back; and
/// then each entry against what its own metric publishes ([`metric_definition_refusal`]).
#[must_use]
pub fn historical_metrics_refusal(
    metrics: &[HistoricalMetric],
) -> Option<super::MetricRequestRefusal> {
    if metrics.is_empty() {
        return Some(super::MetricRequestRefusal::Request(
            super::missing_required_parameter(HISTORICAL_METRICS_PARAMETER),
        ));
    }
    if metrics.len() > HISTORICAL_METRICS_PER_REQUEST_MAXIMUM {
        return Some(super::MetricRequestRefusal::Parameter(
            super::invalid_parameter(HISTORICAL_METRICS_PARAMETER),
        ));
    }
    metrics
        .iter()
        .find_map(metric_definition_refusal)
        .map(super::MetricRequestRefusal::Parameter)
}

/// What each `HistoricalMetricName` publishes as the unit and the statistic it is reported in:
/// `(name, unit, statistic)`, from the operation's own catalog of them
/// (`smithy_query(query="doc",shape="GetMetricDataRequest",member="HistoricalMetrics")`, which
/// states a `Unit:` and a `Statistic:` line per metric). `HOLD_TIME` is the name the model's
/// enum carries for the catalog's `AVG_HOLD_TIME` entry.
///
/// Every value of `com.amazonaws.connect#HistoricalMetricName` is here
/// (`smithy_query(query="shape",shape="HistoricalMetricName")` -> 25 values), so the catalog
/// answers for every metric the request boundary admits.
const HISTORICAL_METRIC_DEFINITIONS: [(&str, &str, &str); 25] = [
    ("ABANDON_TIME", "SECONDS", "AVG"),
    ("AFTER_CONTACT_WORK_TIME", "SECONDS", "AVG"),
    ("API_CONTACTS_HANDLED", "COUNT", "SUM"),
    ("CALLBACK_CONTACTS_HANDLED", "COUNT", "SUM"),
    ("CONTACTS_ABANDONED", "COUNT", "SUM"),
    ("CONTACTS_AGENT_HUNG_UP_FIRST", "COUNT", "SUM"),
    ("CONTACTS_CONSULTED", "COUNT", "SUM"),
    ("CONTACTS_HANDLED", "COUNT", "SUM"),
    ("CONTACTS_HANDLED_INCOMING", "COUNT", "SUM"),
    ("CONTACTS_HANDLED_OUTBOUND", "COUNT", "SUM"),
    ("CONTACTS_HOLD_ABANDONS", "COUNT", "SUM"),
    ("CONTACTS_MISSED", "COUNT", "SUM"),
    ("CONTACTS_QUEUED", "COUNT", "SUM"),
    ("CONTACTS_TRANSFERRED_IN", "COUNT", "SUM"),
    ("CONTACTS_TRANSFERRED_IN_FROM_QUEUE", "COUNT", "SUM"),
    ("CONTACTS_TRANSFERRED_OUT", "COUNT", "SUM"),
    ("CONTACTS_TRANSFERRED_OUT_FROM_QUEUE", "COUNT", "SUM"),
    ("HANDLE_TIME", "SECONDS", "AVG"),
    ("HOLD_TIME", "SECONDS", "AVG"),
    ("INTERACTION_AND_HOLD_TIME", "SECONDS", "AVG"),
    ("INTERACTION_TIME", "SECONDS", "AVG"),
    ("OCCUPANCY", "PERCENT", "AVG"),
    ("QUEUE_ANSWER_TIME", "SECONDS", "AVG"),
    ("QUEUED_TIME", "SECONDS", "MAX"),
    ("SERVICE_LEVEL", "PERCENT", "AVG"),
];

/// The unit and statistic the metric `name` publishes, or `None` for a name the catalog above
/// does not carry — which the request boundary has already refused, since the catalog covers
/// the whole of that member's enum.
#[must_use]
fn historical_metric_definition(name: &str) -> Option<(&'static str, &'static str)> {
    HISTORICAL_METRIC_DEFINITIONS
        .iter()
        .find(|(metric, _, _)| *metric == name)
        .map(|(_, unit, statistic)| (*unit, *statistic))
}

/// Connect's refusal for a metric asked for in a unit other than the one it is reported in:
/// the modelled `InvalidParameterException` (HTTP 400) carrying `The Unit specified for the
/// metric does not match. The Unit for the metric <name> should be <unit>.`
///
/// Fixed text with two variable parts — the metric the request named, and the unit that metric
/// publishes ([`HISTORICAL_METRIC_DEFINITIONS`]) — so the sentence tells the caller which entry
/// to correct and what to; the rejected unit itself is not quoted back.
#[must_use]
pub fn metric_unit_mismatch(name: &str, unit: &str) -> InvalidParameterException {
    InvalidParameterException {
        message: Some(format!(
            "The Unit specified for the metric does not match. The Unit for the metric {name} \
             should be {unit}."
        )),
    }
}

/// Connect's refusal for a metric asked for with a statistic other than the one it is reported
/// in, in the same sentence shape as [`metric_unit_mismatch`]: `The Statistic specified for the
/// metric does not match. The Statistic for the metric <name> should be <statistic>.`
#[must_use]
pub fn metric_statistic_mismatch(name: &str, statistic: &str) -> InvalidParameterException {
    InvalidParameterException {
        message: Some(format!(
            "The Statistic specified for the metric does not match. The Statistic for the \
             metric {name} should be {statistic}."
        )),
    }
}

/// The metric whose own documentation states a threshold rule, and the words this endpoint
/// states that rule in.
///
/// `SERVICE_LEVEL` is the one metric of the catalog whose entry publishes a `Threshold:` line
/// ("For `ThresholdValue`, enter any whole number from 1 to 604800 (inclusive), in seconds. For
/// `Comparison`, you must enter `LT`"), so it is the one metric a request cannot ask for
/// without one. The sentence is fixed text naming that metric.
pub const SERVICE_LEVEL_METRIC: &str = "SERVICE_LEVEL";
/// See [`SERVICE_LEVEL_METRIC`].
pub const SERVICE_LEVEL_THRESHOLD_MESSAGE: &str =
    "You must specify a Threshold when you retrieve SERVICE_LEVEL metrics.";

/// Connect's refusal for a `SERVICE_LEVEL` metric asked for without a threshold: the modelled
/// `InvalidParameterException` (HTTP 400) carrying [`SERVICE_LEVEL_THRESHOLD_MESSAGE`].
#[must_use]
pub fn service_level_threshold_required() -> InvalidParameterException {
    InvalidParameterException {
        message: Some(SERVICE_LEVEL_THRESHOLD_MESSAGE.to_string()),
    }
}

/// How this endpoint judges ONE entry of the metric list, or `None` for one it reports.
///
/// Each metric is reported in exactly the unit and statistic it publishes, so a request asking
/// for one in another is refused rather than answered in the unit it asked for: the unit first,
/// then the statistic, each in its own sentence. A member the request left out asks for no
/// other unit or statistic, so it is not a mismatch. Last comes the threshold the one metric
/// that publishes a threshold rule cannot be retrieved without
/// ([`service_level_threshold_required`]).
#[must_use]
pub fn metric_definition_refusal(metric: &HistoricalMetric) -> Option<InvalidParameterException> {
    let name = metric.name.as_deref()?;
    let (unit, statistic) = historical_metric_definition(name)?;
    if metric.unit.as_deref().is_some_and(|asked| asked != unit) {
        return Some(metric_unit_mismatch(name, unit));
    }
    if metric
        .statistic
        .as_deref()
        .is_some_and(|asked| asked != statistic)
    {
        return Some(metric_statistic_mismatch(name, statistic));
    }
    if name == SERVICE_LEVEL_METRIC && metric.threshold.is_none() {
        return Some(service_level_threshold_required());
    }
    None
}

/// The channels a historical metric request is served for, from its `Filters` member: "VOICE,
/// CHAT, and TASK channels are supported."
///
/// It is the channel scope of a request that names none, not a bound on the ones it may name:
/// the model's `Channel` enum is what a filter value is read against.
pub const SUPPORTED_METRIC_CHANNELS: &[&str] = &["VOICE", "CHAT", "TASK"];

/// `Channel$CHAT`: the channel a chat contact is counted under, because `StartChatContact` is
/// what started it.
pub const CHAT_CHANNEL: &str = "CHAT";

/// The segment attribute a contact's channel subtype travels in, from `StartChatContact`'s own
/// documentation of it: "The types ... are supported ... with a corresponding
/// `connect:Subtype` ... `{"connect:Subtype": {"valueString" : "connect:Guide" }}`".
pub const CONTACT_SUBTYPE_SEGMENT_ATTRIBUTE: &str = "connect:Subtype";

/// The `Grouping` values a contact of this service can fill a dimension for, from the model's
/// own enum (`smithy_query(query="shape",shape="Grouping")`). A grouping outside this set names
/// a dimension no record of this service carries.
const GROUPING_QUEUE: &str = "QUEUE";
/// See [`GROUPING_QUEUE`].
const GROUPING_CHANNEL: &str = "CHANNEL";
/// See [`GROUPING_QUEUE`].
const GROUPING_SUBTYPE: &str = "SUBTYPE";

/// The window a historical metric request asks about: the start is inside it and the end is
/// not, so two adjacent windows account for one instant once.
#[derive(Debug, Clone, Copy)]
pub struct MetricWindow {
    pub start: SystemTime,
    pub end: SystemTime,
}

impl MetricWindow {
    /// Whether `at` falls inside this window.
    #[must_use]
    pub fn holds(&self, at: SystemTime) -> bool {
        at >= self.start && at < self.end
    }
}

/// The window `start` and `end` ask about, or the refusal of a window this endpoint cannot
/// report over.
///
/// The rules are applied in the order the members state them — each bound's own interval
/// first, then the end against the start, then the range's length, then how far back the start
/// reaches — and each is refused in the sentence this endpoint states for THAT rule: the
/// interval ([`metric_time_not_on_interval`]), the order of the bounds
/// ([`metric_time_range_not_valid`]), the length of the range
/// ([`time_range_exceeds_maximum`]) and its reach ([`start_time_outside_24_hours`]). None of
/// them quotes an instant the request sent back.
///
/// A window wholly AHEAD of the call breaks none of them and is served: the members publish how
/// far BACK a window may reach and how long it may be, and neither they nor the operation state
/// a rule about one in the future, so such a request is answered with the report it asks for —
/// empty, since no contact of this service can have arrived yet.
///
/// An instant whose own 24-hour horizon the clock cannot represent is refused by the same
/// member's rule rather than reasoned about: every arithmetic here is checked, because both
/// bounds come off the request.
pub fn metric_window(
    start: &::aws_smithy_types::DateTime,
    end: &::aws_smithy_types::DateTime,
    now: SystemTime,
) -> Result<MetricWindow, InvalidParameterException> {
    let start_at = on_interval(start).ok_or_else(metric_time_not_on_interval)?;
    let end_at = on_interval(end).ok_or_else(metric_time_not_on_interval)?;
    if end_at <= start_at {
        return Err(metric_time_range_not_valid());
    }
    if end_at.duration_since(start_at).unwrap_or_default() > METRIC_WINDOW_MAXIMUM {
        return Err(time_range_exceeds_maximum());
    }
    if start_at
        .checked_add(METRIC_WINDOW_MAXIMUM)
        .is_none_or(|horizon| horizon < now)
    {
        return Err(start_time_outside_24_hours());
    }
    Ok(MetricWindow {
        start: start_at,
        end: end_at,
    })
}

/// The instant `at` names when it falls on [`METRIC_WINDOW_INTERVAL`], or `None` for one that
/// does not — an instant before the epoch, which no interval of this report covers, and one the
/// clock cannot represent at all, which is no instant this endpoint can reason about, included.
/// Every arithmetic on it is checked, because the value comes off the request.
fn on_interval(at: &::aws_smithy_types::DateTime) -> Option<SystemTime> {
    let seconds = u64::try_from(at.secs()).ok()?;
    if at.subsec_nanos() != 0 || seconds % METRIC_WINDOW_INTERVAL.as_secs() != 0 {
        return None;
    }
    SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(seconds))
}

/// What one historical metric request asks the report for, once its window has been read: the
/// scope it narrows to, the dimensions it aggregates by, the metrics it wants, the page it is
/// resuming and the instant it is answered at.
///
/// One value, because every member of it shapes the same report and the token a page hands back
/// has to be checked against all of them (see [`metric_request_digest`]).
#[derive(Debug, Clone, Copy)]
pub struct MetricReportRequest<'request> {
    pub filters: &'request Filters,
    pub groupings: &'request [String],
    pub metrics: &'request [HistoricalMetric],
    pub window: MetricWindow,
    /// The position a `NextToken` named, or `None` for the first page.
    pub cursor: Option<&'request str>,
    pub max_results: Option<i32>,
    pub now: SystemTime,
}

/// The digest of the parameters a request resuming from this report's token has to repeat, from
/// `GetMetricDataResponse$NextToken`: "Subsequent requests that use the token must use the same
/// request parameters as the request that generated the token."
///
/// Every parameter of the request but its own `NextToken` goes in, because every one of them
/// shapes the report the token names a position in. It is a digest rather than the parameters
/// themselves, so the token carries nothing a caller sent back to it.
#[must_use]
pub fn metric_request_digest(instance_id: &str, request: &MetricReportRequest<'_>) -> String {
    let MetricReportRequest {
        filters,
        groupings,
        metrics,
        window,
        max_results,
        ..
    } = request;
    let mut canonical = format!(
        "instance={instance_id}\nstart={}\nend={}\n",
        epoch_seconds(window.start),
        epoch_seconds(window.end)
    );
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
        canonical.push_str(metric.statistic.as_deref().unwrap_or_default());
        canonical.push('|');
        canonical.push_str(metric.unit.as_deref().unwrap_or_default());
        canonical.push('|');
        if let Some(threshold) = metric.threshold.as_ref() {
            canonical.push_str(threshold.comparison.as_deref().unwrap_or_default());
            canonical.push(':');
            canonical.push_str(&threshold.threshold_value.unwrap_or_default().to_string());
        }
        canonical.push('\n');
    }
    canonical.push_str(&format!(
        "maxResults={}\n",
        max_results.unwrap_or_default()
    ));
    hex::encode(Sha256::digest(canonical.as_bytes()))
}

/// Whole seconds since the epoch, for a value that is digested or carried in a token.
fn epoch_seconds(at: SystemTime) -> u64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// The token this report hands back for a page that has more results beyond it: the instant it
/// was issued, the digest of the request that issued it and the key of the last result on the
/// page, in the opaque form every cursor of this service takes
/// ([`super::encode_page_token`]).
#[must_use]
pub fn issue_metric_page_token(cursor: &str, request_digest: &str, now: SystemTime) -> String {
    super::encode_page_token(&format!(
        "{}:{request_digest}:{cursor}",
        epoch_seconds(now)
    ))
}

/// The position in the report `token` names, or the refusal of a token that names none.
///
/// A token this service did not issue, one issued longer than [`METRIC_PAGE_TOKEN_TTL`] ago and
/// one issued for a request carrying different parameters all name no position in THIS report,
/// so each is refused rather than read as a restart from the beginning
/// ([`super::invalid_next_token`], the one sentence every paginated operation of this service
/// states for that cause).
///
/// The instant the token carries comes off the request, so the expiry is computed with checked
/// arithmetic: a token naming an instant the clock cannot represent is one this service cannot
/// have issued.
pub fn metric_page_cursor(
    token: &str,
    request_digest: &str,
    now: SystemTime,
) -> Result<String, InvalidParameterException> {
    let refused = super::invalid_next_token;
    let decoded = super::decode_page_token(token).ok_or_else(refused)?;
    let mut parts = decoded.splitn(3, ':');
    let issued_at = parts
        .next()
        .and_then(|seconds| seconds.parse::<u64>().ok())
        .ok_or_else(refused)?;
    let digest = parts.next().ok_or_else(refused)?;
    let cursor = parts.next().ok_or_else(refused)?;
    if digest != request_digest {
        return Err(refused());
    }
    let expires_at = SystemTime::UNIX_EPOCH
        .checked_add(Duration::from_secs(issued_at))
        .and_then(|issued| issued.checked_add(METRIC_PAGE_TOKEN_TTL))
        .ok_or_else(refused)?;
    if now > expires_at {
        return Err(refused());
    }
    Ok(cursor.to_string())
}

/// One contact of an instance, as both metric endpoints count it: the queue it is waiting in,
/// the channel it was started on, the channel subtype its segment attributes name, when it
/// arrived and when its own window closed. A routing profile and an agent are no member of it,
/// because no operation of this service hands a contact to one.
///
/// It is reached by the real-time endpoint beside this one
/// ([`super::current_metrics`]) as well, so the two count ONE set of facts off one set of
/// records rather than each reading the store its own way.
#[derive(Debug, Clone)]
pub(super) struct ContactFacts {
    /// The queue this contact is waiting in, or `None` for an instance holding no queue it
    /// could be waiting in (`super::InstanceRecord::default_queue`).
    queue: Option<QueueFacts>,
    channel: &'static str,
    subtype: Option<String>,
    arrived_at: SystemTime,
    disconnected_at: SystemTime,
}

/// The queue a report counts a contact under, as both the filter and the dimension name it:
/// `Filters$Queues` admits "both queue IDs and queue ARNs in the same request" and the modelled
/// `QueueReference` a dimension carries holds both.
#[derive(Debug, Clone)]
struct QueueFacts {
    id: String,
    arn: String,
}

impl QueueFacts {
    /// Whether `named` names this queue, in either of the two forms a filter may name it in.
    fn is_named(&self, named: &str) -> bool {
        named == self.id || named == self.arn
    }
}

impl ContactFacts {
    /// The facts of one chat contact: `StartChatContact` started it, so its channel is
    /// [`CHAT_CHANNEL`], its subtype is the one its segment attributes name, and `queue` is the
    /// queue of its own instance it is waiting in.
    fn of_chat(record: &ChatContactRecord, queue: Option<&super::QueueRecord>) -> Self {
        Self {
            queue: queue.map(|queue| QueueFacts {
                id: queue.id.clone(),
                arn: queue.arn.clone(),
            }),
            channel: CHAT_CHANNEL,
            subtype: record
                .segment_attributes
                .get(CONTACT_SUBTYPE_SEGMENT_ATTRIBUTE)
                .and_then(|attribute| attribute.value_string.clone()),
            arrived_at: record.started_at,
            disconnected_at: record.disconnected_at(),
        }
    }

    /// Whether this contact arrived inside `window`.
    fn arrived_in(&self, window: MetricWindow) -> bool {
        window.holds(self.arrived_at)
    }

    /// Whether this contact was disconnected inside `window` by the time `now` — a contact
    /// whose window the clock has not closed yet has not been disconnected at all.
    fn disconnected_in(&self, window: MetricWindow, now: SystemTime) -> bool {
        self.disconnected_at <= now && window.holds(self.disconnected_at)
    }

    /// How long this contact waited before it was disconnected, in seconds.
    fn waited(&self) -> f64 {
        self.disconnected_at
            .duration_since(self.arrived_at)
            .unwrap_or_default()
            .as_secs_f64()
    }

    /// Whether this contact is still waiting in its queue at `now`: it has arrived and neither a
    /// call nor the close of its own window has disconnected it yet. That is what the real-time
    /// endpoint counts, so it is derived from the same two stored instants the historical
    /// endpoint counts off.
    pub(super) fn waiting_at(&self, now: SystemTime) -> bool {
        self.arrived_at <= now && self.disconnected_at > now
    }

    /// How long this contact has been waiting at `now`, in seconds. Zero for a contact that has
    /// not arrived yet, because no instant of it has elapsed.
    pub(super) fn age_at(&self, now: SystemTime) -> f64 {
        now.duration_since(self.arrived_at)
            .unwrap_or_default()
            .as_secs_f64()
    }
}

/// One dimension value a result is reported under: a value a CONTACT of this service carries,
/// because a result stands for the contacts it accounts for.
///
/// The three such values a record here holds: the queue a contact is waiting in, the channel it
/// was started on and the channel subtype its segment attributes name. A routing profile, an
/// agent status, a routing step expression and a validation test type are dimensions no contact
/// of this service carries — nothing here hands a contact to an agent or routes it by an
/// expression — so no record can fill a result dimensioned by one.
#[derive(Debug, Clone)]
enum DimensionValue {
    Queue(QueueFacts),
    Channel(String),
    Subtype(String),
}

impl DimensionValue {
    /// The value's own part of the result's page key.
    fn key(&self) -> &str {
        match self {
            Self::Queue(queue) => &queue.id,
            Self::Channel(channel) => channel,
            Self::Subtype(subtype) => subtype,
        }
    }

    /// Report this value under the modelled `Dimensions` member it belongs to.
    fn report(&self, dimensions: &mut Dimensions) {
        match self {
            Self::Queue(queue) => {
                dimensions.queue = Some(QueueReference {
                    id: Some(queue.id.clone()),
                    arn: Some(queue.arn.clone()),
                });
            }
            Self::Channel(channel) => dimensions.channel = Some(channel.clone()),
            Self::Subtype(subtype) => dimensions.subtype = Some(subtype.clone()),
        }
    }

    /// The value `contact` carries for `grouping`, or `None` when it carries none — which is
    /// every dimension this service keeps no member of, a subtype on a contact started without
    /// one, and a queue on a contact whose instance holds none.
    fn of(contact: &ContactFacts, grouping: &str) -> Option<Self> {
        match grouping {
            GROUPING_QUEUE => contact.queue.clone().map(Self::Queue),
            GROUPING_CHANNEL => Some(Self::Channel(contact.channel.to_string())),
            GROUPING_SUBTYPE => contact.subtype.clone().map(Self::Subtype),
            _ => None,
        }
    }
}

/// What a historical metric counts, as far as the records this service holds account for it.
///
/// The names are the model's own (`HistoricalMetricName`), and each metric's unit and statistic
/// are the ones its documentation publishes for it, which is what says how the per-contact
/// observations below aggregate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MetricBasis {
    /// `CONTACTS_QUEUED` (COUNT, SUM): the contacts that arrived inside the window and are
    /// waiting for an agent to take them.
    ContactsArrived,
    /// `CONTACTS_ABANDONED` (COUNT, SUM): the contacts disconnected inside the window before an
    /// agent answered — which is every contact whose own window the clock has closed, since no
    /// operation of this service answers one.
    ContactsDisconnected,
    /// `ABANDON_TIME` (SECONDS, AVG): how long those contacts waited, averaged.
    DisconnectedWait,
    /// Every other metric: it measures what an AGENT did with a contact — answered, held,
    /// consulted, transferred, missed it, or worked after it — or a ratio over those, and no
    /// operation of this service hands a contact to an agent, so no record accounts for one.
    Unrecorded,
}

impl MetricBasis {
    /// What the metric `name` counts.
    fn of(name: Option<&str>) -> Self {
        match name.unwrap_or_default() {
            "CONTACTS_QUEUED" => Self::ContactsArrived,
            "CONTACTS_ABANDONED" => Self::ContactsDisconnected,
            "ABANDON_TIME" => Self::DisconnectedWait,
            _ => Self::Unrecorded,
        }
    }

    /// The value this basis reports over `counted` — what the contacts of one result account
    /// for, counted once for that result rather than once per metric.
    fn value(self, counted: CountedContacts) -> f64 {
        match self {
            Self::ContactsArrived => counted.arrived,
            Self::ContactsDisconnected => counted.disconnected,
            Self::DisconnectedWait => counted.average_wait,
            Self::Unrecorded => 0.0,
        }
    }
}

/// What the contacts of ONE result account for inside its window: how many arrived, how many
/// were disconnected, and how long those waited on average.
///
/// Counted once per result and then read by every metric of it, so a request naming many
/// metrics costs no second pass over the contacts.
#[derive(Debug, Clone, Copy, Default)]
struct CountedContacts {
    arrived: f64,
    disconnected: f64,
    average_wait: f64,
}

impl CountedContacts {
    /// What `contacts` account for in `window` at `now`.
    fn of(contacts: &[ContactFacts], window: MetricWindow, now: SystemTime) -> Self {
        let mut arrived = 0u32;
        let mut disconnected = 0u32;
        let mut waited = 0.0f64;
        for contact in contacts {
            if contact.arrived_in(window) {
                arrived += 1;
            }
            if contact.disconnected_in(window, now) {
                disconnected += 1;
                waited += contact.waited();
            }
        }
        Self {
            arrived: f64::from(arrived),
            disconnected: f64::from(disconnected),
            average_wait: if disconnected == 0 {
                0.0
            } else {
                waited / f64::from(disconnected)
            },
        }
    }
}

/// One result: the dimension values it is reported under, in the order the request listed its
/// groupings.
///
/// Both metric endpoints report their results under the same dimensions, off the same contact
/// facts, so the grouping lives here once and the real-time endpoint beside this one
/// ([`super::current_metrics`]) groups with it.
#[derive(Debug, Clone, Default)]
pub(super) struct DimensionGroup {
    values: Vec<DimensionValue>,
}

impl DimensionGroup {
    /// The dimension values `contact` carries for `groupings`, or `None` when it carries none
    /// for one of them — such a contact is accounted for by no result of that report.
    pub(super) fn of(contact: &ContactFacts, groupings: &[String]) -> Option<Self> {
        let mut values = Vec::new();
        for grouping in groupings {
            values.push(DimensionValue::of(contact, grouping)?);
        }
        Some(Self { values })
    }

    /// The key this result pages by: its dimension values in grouping order. The summary of a
    /// request with no grouping has no values, so its key is empty — and it is the only result,
    /// so no page ever cuts after it.
    pub(super) fn key(&self) -> String {
        self.values
            .iter()
            .map(DimensionValue::key)
            .collect::<Vec<&str>>()
            .join("/")
    }

    /// The modelled `Dimensions` this result reports, or `None` for the summary of a request
    /// that grouped by nothing, which the operation documents as carrying no dimensions.
    pub(super) fn dimensions(&self) -> Option<Dimensions> {
        if self.values.is_empty() {
            return None;
        }
        let mut dimensions = Dimensions::default();
        for value in &self.values {
            value.report(&mut dimensions);
        }
        Some(dimensions)
    }
}

/// One page of a historical metric report, as the store hands it over: what each result of the
/// page accounts for, and the key the page was cut after while results remain beyond it.
///
/// The page is cut under the store's guard and COUNTED after it is released
/// ([`MetricReportPage::results`]), so one caller's report never holds the shared store while
/// its metrics are counted, and the counting is bounded by the page size rather than by the
/// whole report.
#[derive(Debug)]
pub struct MetricReportPage {
    counted: Vec<(DimensionGroup, CountedContacts)>,
    cut_after: Option<String>,
}

impl MetricReportPage {
    /// The key this page was cut after, while results remain beyond it.
    #[must_use]
    pub fn cut_after(&self) -> Option<&str> {
        self.cut_after.as_deref()
    }

    /// The modelled results of this page: one `HistoricalMetricData` per requested metric
    /// inside each, carrying the metric exactly as the request named it and the value the
    /// contacts of that result account for.
    #[must_use]
    pub fn results(&self, metrics: &[HistoricalMetric]) -> Vec<HistoricalMetricResult> {
        self.counted
            .iter()
            .map(|(group, counted)| HistoricalMetricResult {
                dimensions: group.dimensions(),
                collections: Some(
                    metrics
                        .iter()
                        .map(|metric| HistoricalMetricData {
                            metric: Some(metric.clone()),
                            value: Some(MetricBasis::of(metric.name.as_deref()).value(*counted)),
                        })
                        .collect(),
                ),
            })
            .collect()
    }
}

impl InstanceRecord {
    /// One page of the historical metric report `request` asks this instance for.
    ///
    /// A result stands for metric DATA rather than for a resource: it exists because contacts of
    /// this window carry its dimension values, so a request about resources that saw no contact
    /// reports an empty result list rather than a result of zeroes per resource — and the report
    /// is bounded by the contacts the instance holds rather than by the resources the request
    /// names. What each result of the page accounts for is counted here, once per result; the
    /// metrics themselves are reported from it by [`MetricReportPage::results`], which needs no
    /// access to the store.
    ///
    /// Reporting only: every result is derived from what is already stored and from the clock,
    /// so answering this changes nothing a later caller sees.
    #[must_use]
    pub fn historical_metric_page(&self, request: &MetricReportRequest<'_>) -> MetricReportPage {
        let grouped = self.metric_results_by_key(request);
        // The page is cut before anything is counted, so the work one request can drive is
        // bounded by the page size its own member publishes rather than by the whole report.
        let (page, cut_after) = super::paginate(
            grouped,
            request.cursor,
            request.max_results,
            GET_METRIC_DATA_DEFAULT_PAGE_SIZE,
        );
        MetricReportPage {
            counted: page
                .into_iter()
                .map(|(group, contacts)| {
                    let counted = CountedContacts::of(&contacts, request.window, request.now);
                    (group, counted)
                })
                .collect(),
            cut_after: cut_after.as_deref().and_then(super::decode_page_token),
        }
    }

    /// Every result this report holds, keyed by the key it pages by and so in ascending key
    /// order, each paired with the contacts it accounts for.
    fn metric_results_by_key(
        &self,
        request: &MetricReportRequest<'_>,
    ) -> Vec<(String, (DimensionGroup, Vec<ContactFacts>))> {
        let mut grouped: BTreeMap<String, (DimensionGroup, Vec<ContactFacts>)> = BTreeMap::new();
        let counted = self
            .contacts_in_filter(request.filters)
            .into_iter()
            .filter(|contact| {
                contact.arrived_in(request.window)
                    || contact.disconnected_in(request.window, request.now)
            });
        for contact in counted {
            let Some(group) = DimensionGroup::of(&contact, request.groupings) else {
                continue;
            };
            grouped
                .entry(group.key())
                .or_insert_with(|| (group, Vec::new()))
                .1
                .push(contact);
        }
        grouped.into_iter().collect()
    }

    /// The contacts of this instance `filters` admits.
    ///
    /// A filter list the request carries narrows the report to the resources it names ("Metric
    /// data is retrieved only for the resources associated with the queues or channels included
    /// in the filter"), so a contact has to be one of them for every list the request carried:
    /// the queue it is waiting in has to be one the queue list names, in either of the two forms
    /// that list admits, and its channel and subtype likewise. A list naming resources no
    /// contact of this service carries — routing profiles, agent statuses, routing step
    /// expressions, validation test types — admits none of them.
    ///
    /// A contact of a channel this endpoint does not serve is out of its scope whatever the
    /// filter says, because the endpoint publishes the channels it serves
    /// ([`SUPPORTED_METRIC_CHANNELS`]).
    ///
    /// Both metric endpoints narrow by the same filter off the same records, so the real-time
    /// endpoint beside this one ([`super::current_metrics`]) reads its contacts here too.
    pub(super) fn contacts_in_filter(&self, filters: &Filters) -> Vec<ContactFacts> {
        if named(filters.routing_profiles.as_ref())
            || named(filters.routing_step_expressions.as_ref())
            || named(filters.agent_statuses.as_ref())
            || named(filters.validation_test_types.as_ref())
        {
            return Vec::new();
        }
        let queue = self.default_queue();
        self.chat_contacts
            .values()
            .map(|record| ContactFacts::of_chat(record, queue))
            .filter(|contact| SUPPORTED_METRIC_CHANNELS.contains(&contact.channel))
            .filter(|contact| {
                filters.queues.as_ref().is_none_or(|queues| {
                    queues.is_empty()
                        || contact
                            .queue
                            .as_ref()
                            .is_some_and(|queue| queues.iter().any(|named| queue.is_named(named)))
                })
            })
            .filter(|contact| {
                filters.channels.as_ref().is_none_or(|channels| {
                    channels.is_empty() || channels.iter().any(|named| named == contact.channel)
                })
            })
            .filter(|contact| {
                filters.subtypes.as_ref().is_none_or(|subtypes| {
                    subtypes.is_empty()
                        || subtypes
                            .iter()
                            .any(|named| Some(named.as_str()) == contact.subtype.as_deref())
                })
            })
            .collect()
    }
}

/// Whether a filter list names anything at all: an absent list and an empty one narrow nothing.
fn named(values: Option<&Vec<String>>) -> bool {
    values.is_some_and(|values| !values.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The catalog answers for EVERY metric the request boundary admits: a metric whose entry
    /// this file does not carry would be judged by no rule at all, so the catalog is checked
    /// against the set the model generates (`HISTORICAL_METRIC_NAME_VALUES`) rather than only
    /// against the entries a case names.
    #[test]
    fn the_catalog_carries_every_metric_the_model_declares() {
        for name in crate::ops::types::HISTORICAL_METRIC_NAME_VALUES {
            let definition = historical_metric_definition(name);
            assert!(
                definition.is_some(),
                "metric {name:?}: expected a published unit and statistic, got {definition:?}"
            );
        }
        assert_eq!(
            HISTORICAL_METRIC_DEFINITIONS.len(),
            crate::ops::types::HISTORICAL_METRIC_NAME_VALUES.len(),
            "the catalog carries one entry per metric the model declares, got {} against {}",
            HISTORICAL_METRIC_DEFINITIONS.len(),
            crate::ops::types::HISTORICAL_METRIC_NAME_VALUES.len()
        );
    }

    /// An instant on the five-minute interval, as a modelled timestamp.
    fn aligned(seconds: u64) -> ::aws_smithy_types::DateTime {
        ::aws_smithy_types::DateTime::from_secs(
            i64::try_from(seconds - seconds % METRIC_WINDOW_INTERVAL.as_secs())
                .expect("an instant after the epoch"),
        )
    }

    /// The instant a window bound is read as.
    fn instant(seconds: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
    }

    /// The largest multiple of [`METRIC_WINDOW_INTERVAL`] a timestamp's seconds can carry: the
    /// top of the range the modelled `Timestamp` admits, where the clock's own arithmetic runs
    /// out.
    fn clock_ceiling() -> i64 {
        let interval = i64::try_from(METRIC_WINDOW_INTERVAL.as_secs()).expect("the interval");
        i64::MAX - i64::MAX % interval
    }

    /// An instant on the five-minute interval the whole suite is placed relative to, and the
    /// instant the call is made at, so no case depends on when it runs. It is itself a multiple
    /// of the interval (`1_699_999_800 / 300 = 5_666_666`).
    const CALLED_AT: u64 = 1_699_999_800;

    /// RULE: both bounds fall on the five-minute interval, the end follows the start, the range
    /// is no longer than 24 hours and the start is no earlier than 24 hours before the call —
    /// every one of them refused in the sentence this endpoint states for the rule it broke:
    /// the shape of the range in one, how far back it reaches in the other.
    #[test]
    fn the_window_rules_span_both_bounds() {
        let interval = METRIC_WINDOW_INTERVAL.as_secs();
        let day = METRIC_WINDOW_MAXIMUM.as_secs();
        let now = instant(CALLED_AT);
        let aligned_now = aligned(CALLED_AT);
        let start = aligned(CALLED_AT - interval);

        let window = metric_window(&start, &aligned_now, now).expect("an aligned window");
        assert!(
            window.holds(window.start) && !window.holds(window.end),
            "case an aligned window: the start is inside it and the end is not"
        );

        // (case, start, end, the sentence it is refused in): every way the window's own clauses
        // can be broken.
        let rows: Vec<(&str, ::aws_smithy_types::DateTime, ::aws_smithy_types::DateTime, &str)> = vec![
            (
                "a start off the interval",
                ::aws_smithy_types::DateTime::from_secs(
                    i64::try_from(CALLED_AT - interval + 1).expect("an instant after the epoch"),
                ),
                aligned_now,
                METRIC_TIME_INTERVAL_MESSAGE,
            ),
            (
                "an end off the interval",
                start,
                ::aws_smithy_types::DateTime::from_secs(
                    i64::try_from(CALLED_AT - 1).expect("an instant after the epoch"),
                ),
                METRIC_TIME_INTERVAL_MESSAGE,
            ),
            ("an end at the start", start, start, METRIC_TIME_RANGE_MESSAGE),
            (
                "an end before the start",
                aligned_now,
                start,
                METRIC_TIME_RANGE_MESSAGE,
            ),
            (
                // A range past the bound whose start is itself still inside the reach the start
                // admits: the range's own length is what it broke.
                "a range one interval past 24 hours",
                aligned(CALLED_AT - interval),
                aligned(CALLED_AT + day),
                TIME_RANGE_EXCEEDS_MESSAGE,
            ),
            (
                "a start one interval past 24 hours before the call",
                aligned(CALLED_AT - day - interval),
                aligned(CALLED_AT - day),
                START_TIME_WITHIN_24_HOURS_MESSAGE,
            ),
            (
                // The largest multiple of the interval an i64 of seconds can carry, less one
                // interval: a start whose own 24-hour horizon the clock cannot represent, which
                // is refused by that member's rule rather than reasoned about.
                "a start whose 24-hour horizon the clock cannot represent",
                ::aws_smithy_types::DateTime::from_secs(clock_ceiling() - 300),
                ::aws_smithy_types::DateTime::from_secs(clock_ceiling()),
                START_TIME_WITHIN_24_HOURS_MESSAGE,
            ),
        ];
        for (case, start, end, expected) in rows {
            let refusal = metric_window(&start, &end, now)
                .err()
                .unwrap_or_else(|| panic!("case {case:?}: expected a refusal"));
            assert_eq!(
                refusal.message.as_deref(),
                Some(expected),
                "case {case:?}: expected {expected:?}, got {:?}",
                refusal.message
            );
        }

        // The far ends of the same two bounds: a window that starts exactly 24 hours before the
        // call, one of exactly 24 hours, and the shortest range there is, are all served.
        for (case, start, end) in [
            (
                "the oldest start admitted",
                aligned(CALLED_AT - day),
                aligned(CALLED_AT - day + interval),
            ),
            (
                "the longest range admitted",
                aligned(CALLED_AT - day),
                aligned_now,
            ),
            (
                "the shortest range there is",
                aligned(CALLED_AT - interval),
                aligned_now,
            ),
        ] {
            assert!(
                metric_window(&start, &end, now).is_ok(),
                "case {case:?}: expected the window served"
            );
        }
    }

    /// RULE: a page token names a position in THIS report for five minutes — a token this
    /// service did not issue, an expired one and one issued for other parameters all name none.
    #[test]
    fn a_page_token_names_a_position_in_its_own_report_for_five_minutes() {
        let now = instant(CALLED_AT);
        let digest = "0123456789abcdef";
        let token = issue_metric_page_token("QUEUE-1/CHAT", digest, now);

        assert_eq!(
            metric_page_cursor(&token, digest, now).ok().as_deref(),
            Some("QUEUE-1/CHAT"),
            "case the token just issued: expected its own cursor"
        );
        assert!(
            metric_page_cursor(&token, digest, now + METRIC_PAGE_TOKEN_TTL).is_ok(),
            "case the last instant of its five minutes: expected it resumed"
        );

        // (case, the token, the digest of the request resuming from it)
        let rows: Vec<(&str, String, &str)> = vec![
            ("text no cursor of this service is", "not-a-token".to_string(), digest),
            ("an odd hex length", "abc".to_string(), digest),
            ("hex that is no cursor at all", "ffff".to_string(), digest),
            (
                "a cursor carrying no digest",
                super::super::encode_page_token("1700000000"),
                digest,
            ),
            (
                "a token of a request carrying other parameters",
                token.clone(),
                "fedcba9876543210",
            ),
            (
                "a token naming an instant the clock cannot represent",
                super::super::encode_page_token(&format!("{}:{digest}:QUEUE-1", u64::MAX)),
                digest,
            ),
        ];
        for (case, token, digest) in rows {
            let refusal = metric_page_cursor(&token, digest, now)
                .err()
                .unwrap_or_else(|| panic!("case {case:?}: expected a refusal"));
            assert_eq!(
                refusal.message.as_deref(),
                Some(super::super::INVALID_NEXT_TOKEN_MESSAGE),
                "case {case:?}: expected the token refusal's sentence, got {:?}",
                refusal.message
            );
        }

        let expired = metric_page_cursor(
            &token,
            digest,
            now + METRIC_PAGE_TOKEN_TTL + Duration::from_secs(1),
        );
        assert!(
            expired.is_err(),
            "case one second past its five minutes: expected a refusal, got {expired:?}"
        );
    }

    /// RULE: the metrics this service holds a record for count the contacts that arrived and
    /// were disconnected inside the window, and every metric measuring what an agent did with a
    /// contact is reported as zero.
    #[test]
    fn a_metric_counts_only_what_a_record_accounts_for() {
        let now = instant(CALLED_AT);
        let window = MetricWindow {
            start: instant(CALLED_AT - 300),
            end: instant(CALLED_AT),
        };
        let contact = ContactFacts {
            queue: None,
            channel: CHAT_CHANNEL,
            subtype: None,
            arrived_at: instant(CALLED_AT - 200),
            disconnected_at: instant(CALLED_AT - 100),
        };
        let counted = CountedContacts::of(std::slice::from_ref(&contact), window, now);

        // (case, metric name, the value its basis reports)
        let rows: Vec<(&str, &str, f64)> = vec![
            ("a contact that arrived inside it", "CONTACTS_QUEUED", 1.0),
            (
                "a contact disconnected inside it",
                "CONTACTS_ABANDONED",
                1.0,
            ),
            ("how long that one waited", "ABANDON_TIME", 100.0),
            ("a contact an agent answered", "CONTACTS_HANDLED", 0.0),
            ("how long an agent held one", "HOLD_TIME", 0.0),
            ("the share of agents' time", "OCCUPANCY", 0.0),
        ];
        for (case, name, expected) in rows {
            let value = MetricBasis::of(Some(name)).value(counted);
            assert!(
                (value - expected).abs() < f64::EPSILON,
                "case {case:?} ({name}): expected {expected}, got {value}"
            );
        }

        // A contact whose own window the clock has not closed yet was not disconnected at all.
        let running = [ContactFacts {
            disconnected_at: instant(CALLED_AT + 500),
            ..contact
        }];
        let window = MetricWindow {
            start: instant(CALLED_AT - 300),
            end: instant(CALLED_AT + 600),
        };
        assert!(
            MetricBasis::of(Some("CONTACTS_ABANDONED"))
                .value(CountedContacts::of(&running, window, now))
                .abs()
                < f64::EPSILON,
            "case a contact still inside its own window: expected no disconnection counted"
        );
    }
}
