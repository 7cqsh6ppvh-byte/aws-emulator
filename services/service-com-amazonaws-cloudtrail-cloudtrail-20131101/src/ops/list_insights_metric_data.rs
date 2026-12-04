// SPDX-License-Identifier: CC0-1.0

//! @op ListInsightsMetricData
//!
//! Reports ONE Insights metric series — the API call rate (`ApiCallRateInsight`) or
//! the error rate (`ApiErrorRateInsight`) of one `EventSource`/`EventName` pair — as
//! a list of period-aligned timestamps and the value measured in each period.
//!
//! What this handler computes, and from what:
//!
//! * the SERIES IDENTITY (`EventSource`, `EventName`, `InsightType`, plus `ErrorCode`
//!   for the error-rate type, which is keyed by the error it counts) is the one the
//!   request names; the model declares all four on the response as well. `ErrorCode`
//!   and `InsightType` are COUPLED in both directions: the error-rate type needs the
//!   error naming the series, and every other type names no error at all, so either
//!   half of the mis-pairing is refused with `InvalidParameterException` before any
//!   data is served.
//! * the WINDOW is `[StartTime, EndTime)` — the start "is inclusive", the end "is
//!   exclusive" — defaulting to "90 days before the time of request" and to "the time
//!   of request". A `StartTime` further in the past than the longest retention the
//!   service carries is refused with `InvalidParameterException`, because no period
//!   ever held a data point there; inside that window the bounds are clamped to what
//!   the service can hold: no data point exists after the time of request, and none
//!   before the requested `Period`'s retention cutoff (60s/15 days, 300s/63 days,
//!   3600s/90 days; each cutoff is inclusive). So how many periods a report spans is
//!   the service's to bound, not the caller's.
//! * the DATA POINTS sit on multiples of `Period` since the epoch, so one instant
//!   falls in the same data point whatever window asks about it, and a `Period` the
//!   service does not serve is refused with `InvalidParameterException`.
//! * each point's VALUE is the rate CloudTrail measured for the series in that
//!   period. CloudTrail derives an Insights metric from the Insights events it
//!   generates out of the API traffic it observes on a trail; nothing in this
//!   emulator observes that traffic and no operation records an Insights event, so no
//!   period of any series carries a measurement. That is what makes the default
//!   `DataType` of `NonZeroData` ("type of data points to return") report no data
//!   point at all — it reports the measurements, of which there are none — while
//!   `FillWithZeros` reports the window's periods with a zero where nothing was
//!   measured.
//! * `MaxResults` bounds the page (default 21600 — the most 1-minute points 15 days
//!   of 60-second retention can hold) and `NextToken` names the epoch second of the
//!   data point the next page resumes at.
//! * `TrailARN` is the ARN of the trail the request named, resolved through the same
//!   trail registry ([`crate::state`]) every other trail operation reads. The
//!   resolution DECIDES the call: a `TrailName` naming no trail in this account and
//!   Region names no series either, so it is refused with `InvalidParameterException`
//!   rather than answered with an empty series a caller cannot tell from a trail that
//!   measured nothing.
//!
//! Two of the contract's conditions are NOT applied, and `OperationNotPermittedException`
//! is therefore never returned: the permissions the doc below lists
//! (`cloudtrail:LookupEvents`, `cloudtrail:ListInsightsData`) and the organization
//! rule for data-event Insights need a caller principal and an organization
//! membership this emulator does not carry, and the "trails that have enabled
//! Insights" condition needs Insights enabled on a trail, which no operation does yet
//! (`PutInsightSelectors` is still a scaffold stub with its own issue). A series is
//! reported to any caller instead — which, as above, holds no measurement.
//!
//! It is a REPORTING operation: it writes nothing.
//!
//! ## Shape of an operation
//!
//! Each operation is a struct that owns the shared engine and implements
//! [`smithy_server_runtime::Operation`]. The framework constructs one per service via
//! `ListInsightsMetricData::new(engine)` and drives it through the centralized request walk:
//! deserialize → validate → `handle` → serialize. You write ONLY the `handle` body.
//!
//! ## Reaching this service's state
//!
//! The engine is held on `self` (constructor-injected), NOT passed per request — so
//! engine access is guaranteed by the time any request runs. Reach the store through
//! [`crate::state::service_state`] and read and write it through the guard it hands back:
//!
//! ```ignore
//!     let state = crate::state::service_state(&*self.engine)
//!         .ok_or(/* a modelled server error */)?;
//!     state.lock().your_field = /* ... */;
//! ```
//!
//! `ctx` ([`smithy_server_runtime::OperationContext`]) carries request metadata only —
//! headers, URI, method, and anything middleware placed in `ctx.parts().extensions`.
//! The engine is NOT reached through `ctx`.
//!
//! @generated by the emulator core scaffold op-stub generator.
//! Shared types live in `super::types`; the error channel in `crate::scaffolded`.
//!
//! ---
//!
//! # Modeled contract for `ListInsightsMetricData`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-cloudtrail-cloudtrail-20131101/smithy-model/com-amazonaws-cloudtrail-cloudtrail-20131101.json")
//! ```
//!
//! Returns Insights metrics data for trails that have enabled Insights. The request must
//! include the EventSource, EventName, and InsightType parameters. If the InsightType is
//! set to ApiErrorRateInsight, the request must also include the ErrorCode parameter. The
//! following are the available time periods for ListInsightsMetricData. Each cutoff is
//! inclusive. Data points with a period of 60 seconds (1-minute) are available for 15 days.
//! Data points with a period of 300 seconds (5-minute) are available for 63 days. Data
//! points with a period of 3600 seconds (1 hour) are available for 90 days. To use
//! ListInsightsMetricData operation, you must have the following permissions: If
//! ListInsightsMetricData is invoked with TrailName parameter, access to the
//! ListInsightsMetricData API operation is linked to the cloudtrail:LookupEvents action and
//! cloudtrail:ListInsightsData. To use this operation, you must have permissions to perform
//! the cloudtrail:LookupEvents and cloudtrail:ListInsightsData action on the specific
//! trail. If ListInsightsMetricData is invoked without TrailName parameter, access to the
//! ListInsightsMetricData API operation is linked to the cloudtrail:LookupEvents action
//! only. To use this operation, you must have permissions to perform the
//! cloudtrail:LookupEvents action. For data event Insights on organization trails, only the
//! management account and delegated administrator accounts can call ListInsightsMetricData.
//! For these callers, the API returns Insights metrics only for the caller's own account.
//! Member accounts cannot call this API on organization trails.
//!
//! ## Input
//!
//! * `DataType` (InsightsMetricDataType, one of: FillWithZeros | NonZeroData) — Type of data
//!   points to return. Valid values are NonZeroData and FillWithZeros. The default is
//!   NonZeroData.
//! * `EndTime` (Date) — Specifies, in UTC, the end time for time-series data. The value
//!   specified is exclusive; results include data points up to the specified time stamp. The
//!   default is the time of request.
//! * `ErrorCode` (ErrorCode, len 0..128, pattern ^[\w\d\s_.,\-:\[\]]+$) — Conditionally
//!   required if the InsightType parameter is set to ApiErrorRateInsight. If returning
//!   metrics for the ApiErrorRateInsight Insights type, this is the error to retrieve data
//!   for. For example, AccessDenied.
//! * `EventName` (EventName, len 0..128, pattern ^[A-Za-z0-9_]+$) **required** — The name of
//!   the event, typically the Amazon Web Services API on which unusual levels of activity
//!   were recorded.
//! * `EventSource` (EventSource, len 0..256, pattern ^[a-z0-9_-]+\.amazonaws\.com$)
//!   **required** — The Amazon Web Services service to which the request was made, such as
//!   iam.amazonaws.com or s3.amazonaws.com.
//! * `InsightType` (InsightType, one of: ApiCallRateInsight | ApiErrorRateInsight)
//!   **required** — The type of CloudTrail Insights event, which is either ApiCallRateInsight
//!   or ApiErrorRateInsight. The ApiCallRateInsight Insights type analyzes write-only
//!   management API calls that are aggregated per minute against a baseline API call volume.
//!   The ApiErrorRateInsight Insights type analyzes management API calls that result in error
//!   codes.
//! * `MaxResults` (InsightsMetricMaxResults, range 1..21600) — The maximum number of data
//!   points to return. Valid values are integers from 1 to 21600. The default value is 21600.
//! * `NextToken` (InsightsMetricNextToken, len 1..5000) — Returned if all datapoints can't be
//!   returned in a single call. For example, due to reaching MaxResults. Add this parameter
//!   to the request to continue retrieving results starting from the last evaluated point.
//! * `Period` (InsightsMetricPeriod, range 60..3600) — Granularity of data to retrieve, in
//!   seconds. Valid values are 60, 300, and 3600. If you specify any other value, you will
//!   get an error. The default is 3600 seconds.
//! * `StartTime` (Date) — Specifies, in UTC, the start time for time-series data. The value
//!   specified is inclusive; results include data points with the specified time stamp. The
//!   default is 90 days before the time of request.
//! * `TrailName` (String) — The Amazon Resource Name(ARN) or name of the trail for which you
//!   want to retrieve Insights metrics data. This parameter should only be provided to fetch
//!   Insights metrics data generated on trails logging data events. This parameter is not
//!   required for Insights metric data generated on trails logging management events.
//!
//! ## Output
//!
//! * `ErrorCode` (ErrorCode, len 0..128, pattern ^[\w\d\s_.,\-:\[\]]+$) — Only returned if
//!   InsightType parameter was set to ApiErrorRateInsight. If returning metrics for the
//!   ApiErrorRateInsight Insights type, this is the error to retrieve data for. For example,
//!   AccessDenied.
//! * `EventName` (EventName, len 0..128, pattern ^[A-Za-z0-9_]+$) — The name of the event,
//!   typically the Amazon Web Services API on which unusual levels of activity were recorded.
//! * `EventSource` (EventSource, len 0..256, pattern ^[a-z0-9_-]+\.amazonaws\.com$) — The
//!   Amazon Web Services service to which the request was made, such as iam.amazonaws.com or
//!   s3.amazonaws.com.
//! * `InsightType` (InsightType, one of: ApiCallRateInsight | ApiErrorRateInsight) — The type
//!   of CloudTrail Insights event, which is either ApiCallRateInsight or ApiErrorRateInsight.
//!   The ApiCallRateInsight Insights type analyzes write-only management API calls that are
//!   aggregated per minute against a baseline API call volume. The ApiErrorRateInsight
//!   Insights type analyzes management API calls that result in error codes.
//! * `NextToken` (InsightsMetricNextToken, len 1..5000) — Only returned if the full results
//!   could not be returned in a single query. You can set the NextToken parameter in the next
//!   request to this value to continue retrieval.
//! * `Timestamps` (Timestamps) — List of timestamps at intervals corresponding to the
//!   specified time period.
//! * `TrailARN` (String) — Specifies the ARN of the trail. This is only returned when
//!   Insights is enabled on a trail logging data events.
//! * `Values` (InsightsMetricValues) — List of values representing the API call rate or error
//!   rate at each timestamp. The number of values is equal to the number of timestamps.
//!
//! ## Errors
//!
//! * `InvalidParameterException` (HTTP 400) — The request includes a parameter that is not
//!   valid.
//! * `InvalidTrailNameException` (HTTP 400) — This exception is thrown when the provided
//!   trail name is not valid. Trail names must meet the following requirements: Contain only
//!   ASCII letters (a-z, A-Z), numbers (0-9), periods (.), underscores (_), or dashes (-)
//!   Start with a letter or number, and end with a letter or number Be between 3 and 128
//!   characters Have no adjacent periods, underscores or dashes. Names like my-_namespace and
//!   my--namespace are not valid. Not be in IP address format (for example, 192.168.5.4)
//! * `OperationNotPermittedException` (HTTP 400) — This exception is thrown when the
//!   requested operation is not permitted.
//! * `UnsupportedOperationException` (HTTP 400) — This exception is thrown when the requested
//!   operation is not supported.

#[allow(unused_imports)]
use super::types::*;

/// Each `Period` the service serves, and how many days back its data points reach.
///
/// From the operation doc: "The following are the available time periods for
/// ListInsightsMetricData. Each cutoff is inclusive. Data points with a period of 60
/// seconds (1-minute) are available for 15 days. Data points with a period of 300
/// seconds (5-minute) are available for 63 days. Data points with a period of 3600
/// seconds (1 hour) are available for 90 days."
///
/// It is also what refuses a `Period` the service does not serve: the model's own
/// `range 60..3600` is enforced before this handler runs and admits 61 and 2999,
/// which the doc ("Valid values are 60, 300, and 3600. If you specify any other
/// value, you will get an error") does not.
const PERIOD_RETENTION_DAYS: [(i32, i64); 3] = [(60, 15), (300, 63), (3600, 90)];

/// From the model doc for `ListInsightsMetricDataRequest$Period`: "The default is
/// 3600 seconds."
const DEFAULT_PERIOD: i32 = 3600;

/// From the model doc for `ListInsightsMetricDataRequest$MaxResults`: "Valid values
/// are integers from 1 to 21600. The default value is 21600."
const DEFAULT_MAX_RESULTS: i32 = 21_600;

/// From the model doc for `ListInsightsMetricDataRequest$StartTime`: "The default is
/// 90 days before the time of request."
const DEFAULT_LOOKBACK_DAYS: i64 = 90;

/// Seconds in a day, the unit the retention cutoffs above are documented in.
const SECONDS_PER_DAY: i64 = 86_400;

/// `InsightsMetricDataType` as the model enumerates it
/// (`super::types::INSIGHTS_METRIC_DATA_TYPE_VALUES`): report every period in the
/// window, including the ones that measured nothing.
const DATA_TYPE_FILL_WITH_ZEROS: &str = "FillWithZeros";

/// `InsightType` as the model enumerates it (`super::types::INSIGHT_TYPE_VALUES`):
/// the type whose series is keyed by an error code as well.
const INSIGHT_TYPE_API_ERROR_RATE: &str = "ApiErrorRateInsight";

/// How CloudTrail words an `ErrorCode` missing from the one insight type whose series is
/// keyed by an error: the fixed text for that error class around its single variable part,
/// the `InsightType` value copied from the request.
///
/// `ErrorCode` is "conditionally required if the InsightType parameter is set to
/// ApiErrorRateInsight", so the member the refusal names is `ErrorCode` and the condition it
/// states is the insight type that was asked for.
fn error_code_required_message(insight_type: &str) -> String {
    format!("ErrorCode must be provided with the InsightType {insight_type}.")
}

/// How CloudTrail words an `ErrorCode` sent with an insight type whose series is not keyed by
/// an error: the fixed text for that error class around the same single variable part.
///
/// `ErrorCode` is "only returned if InsightType parameter was set to ApiErrorRateInsight", so
/// for every other value of the enum the member names nothing and carrying it is a parameter
/// that is not valid rather than a filter the service silently drops.
fn error_code_forbidden_message(insight_type: &str) -> String {
    format!("ErrorCode must be empty with the InsightType {insight_type}.")
}

/// How far back a data point of `period` seconds reaches, in seconds, or `None` for
/// a period this service does not serve. See [`PERIOD_RETENTION_DAYS`].
fn retention_seconds(period: i32) -> Option<i64> {
    PERIOD_RETENTION_DAYS
        .iter()
        .find(|(served, _)| *served == period)
        .map(|(_, days)| days * SECONDS_PER_DAY)
}

/// How far into the past a `StartTime` may reach: the longest retention any `Period`
/// this service serves carries ([`PERIOD_RETENTION_DAYS`]), in days.
///
/// A start older than that asks about data points no period of this service ever held,
/// so there is no window to clamp it into — which is why the recorded response refuses
/// it instead of answering with a shorter series. It is also the lookback `StartTime`
/// defaults to ("the default is 90 days before the time of request"), read off the
/// retention table so the bound and the cutoffs cannot drift apart.
fn max_lookback_days() -> i64 {
    PERIOD_RETENTION_DAYS
        .iter()
        .map(|(_, days)| *days)
        .max()
        .unwrap_or(DEFAULT_LOOKBACK_DAYS)
}

/// The refusal text for a `StartTime` further in the past than [`max_lookback_days`]:
/// the fixed sentence the recorded response carries, stating the bound the service
/// enforces and no part of the request — neither the start it was given, nor the
/// member's name, nor the age it computed.
fn start_time_too_old_message() -> String {
    format!(
        "The start time cannot be greater than {} days in the past.",
        max_lookback_days()
    )
}

/// The periods this service serves, for a refusal that names the rule it broke.
fn served_periods() -> String {
    PERIOD_RETENTION_DAYS
        .iter()
        .map(|(period, _)| period.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The epoch second this call is served at — "the time of request", which both time
/// bounds and every retention cutoff are measured from.
fn request_time() -> i64 {
    ::aws_smithy_types::DateTime::from(::std::time::SystemTime::now()).secs()
}

/// How CloudTrail words a `TrailName` that names no trail it can report a series for:
/// the fixed text for that error class around the one variable part, the identifier
/// copied from the request exactly as it was written.
///
/// `TrailName` is "the Amazon Resource Name(ARN) or name of the trail", and a trail name
/// is scoped to one account and Region, so an identifier naming no trail there names no
/// trail at all — whichever of the two forms it was written in, and whether the trail was
/// never created or has since been deleted.
fn unresolvable_trail_name_message(identifier: &str) -> String {
    format!("The TrailName {identifier} is not a valid trail name or ARN.")
}

/// How CloudTrail words a `NextToken` it cannot read back: the fixed text for that error
/// class around the one variable part, the token copied from the request verbatim.
///
/// A pagination token is the service's own to mint, so a token it cannot read back is one
/// it never issued — forged, altered, or minted for a page this call does not continue —
/// and the refusal is about the token alone. No other member of the request is part of it:
/// a token that cannot be read says nothing about the window, the series or the period the
/// call asked for.
fn unreadable_next_token_message(token: &str) -> String {
    format!("NextToken could not be deserialized: {token}")
}

/// `InvalidParameterException` (HTTP 400): "the request includes a parameter that is
/// not valid". The text is built from the request, naming the member and the rule it
/// broke, so a caller can fix the call from it alone.
fn invalid_parameter(message: String) -> ListInsightsMetricDataError {
    ListInsightsMetricDataErrorModeled::InvalidParameterException(InvalidParameterException {
        message: Some(message),
    })
    .into()
}

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `ListInsightsMetricDataError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-cloudtrail-cloudtrail-20131101.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `ListInsightsMetricDataError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.cloudtrail#ListInsightsMetricData")]
#[derive(Debug)]
pub enum ListInsightsMetricDataErrorModeled {
    InvalidParameterException(InvalidParameterException),
    InvalidTrailNameException(InvalidTrailNameException),
    OperationNotPermittedException(OperationNotPermittedException),
    UnsupportedOperationException(UnsupportedOperationException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::list_insights_metric_data::ListInsightsMetricDataError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type ListInsightsMetricDataError = crate::scaffolded::Scaffolded<ListInsightsMetricDataErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<ListInsightsMetricDataErrorModeled> for ListInsightsMetricDataError {
    fn from(modeled: ListInsightsMetricDataErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `ListInsightsMetricData` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct ListInsightsMetricData<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> ListInsightsMetricData<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for ListInsightsMetricData<Eng>
{
    type Input = ListInsightsMetricDataInput;
    type Output = ListInsightsMetricDataOutput;
    type Error = ListInsightsMetricDataError;

    const NAME: &'static str = "ListInsightsMetricData";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::LIST_INSIGHTS_METRIC_DATA_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::LIST_INSIGHTS_METRIC_DATA_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        let now = request_time();

        // "Granularity of data to retrieve, in seconds": the grid the data points
        // sit on, and — through its retention cutoff — how far back they reach.
        let requested_period = input.period.unwrap_or(DEFAULT_PERIOD);
        let Some(retention) = retention_seconds(requested_period) else {
            return Err(invalid_parameter(format!(
                "Period must be one of {} seconds, not {requested_period}.",
                served_periods()
            )));
        };
        let period = i64::from(requested_period);

        // `ErrorCode` and `InsightType` are one COUPLED pair, and both directions of
        // the coupling decide the call. `ErrorCode` is "conditionally required if the
        // InsightType parameter is set to ApiErrorRateInsight": that series counts one
        // error, so without the error named there is no series to report. It is also
        // "only returned if InsightType parameter was set to ApiErrorRateInsight", so
        // for every OTHER value of the enum the member names no series either — a code
        // sent with one of those is a parameter that is not valid, not a filter to
        // drop, because a caller that mis-paired the two would otherwise be served an
        // unfiltered series it never asked for.
        let error_rate = input.insight_type == INSIGHT_TYPE_API_ERROR_RATE;
        let error_code = input.error_code.clone();
        match (error_rate, error_code.is_some()) {
            (true, false) => {
                return Err(invalid_parameter(error_code_required_message(
                    &input.insight_type,
                )))
            }
            (false, true) => {
                return Err(invalid_parameter(error_code_forbidden_message(
                    &input.insight_type,
                )))
            }
            _ => {}
        }

        // The window: "the value specified is inclusive" for `StartTime`, "the value
        // specified is exclusive" for `EndTime`, each defaulted from the time of
        // request.
        let requested_end = input.end_time.map_or(now, |at| at.secs());
        let requested_start = input
            .start_time
            .map_or(now - DEFAULT_LOOKBACK_DAYS * SECONDS_PER_DAY, |at| at.secs());
        // Insights metric data is queryable only over the window the service retains
        // ([`max_lookback_days`]): a start further back than that is a parameter that
        // is not valid, rather than a window silently shortened to what is held.
        if requested_start < now - max_lookback_days() * SECONDS_PER_DAY {
            return Err(invalid_parameter(start_time_too_old_message()));
        }
        if requested_start > requested_end {
            return Err(invalid_parameter(format!(
                "StartTime ({requested_start}) must not be later than EndTime \
                 ({requested_end}), in seconds since the epoch."
            )));
        }
        // No data point exists after the time of request — which is why that is
        // `EndTime`'s own default — so a window extended past it ends there. Both
        // bounds are clamped to what the service can hold, so the number of periods
        // the window spans is the service's to bound and not the caller's.
        let end = requested_end.min(now);
        // "Each cutoff is inclusive": a data point of this period exists only back to
        // the cutoff, so a window reaching further back simply starts at it.
        let start = requested_start.max(now - retention);

        // A token this service issued names the epoch second of the data point the
        // next page resumes at, which is always on the period grid; anything else
        // never came from here.
        let resume = match input.next_token.as_deref() {
            None => None,
            Some(token) => Some(
                token
                    .parse::<i64>()
                    .ok()
                    .filter(|at| at.rem_euclid(period) == 0)
                    .ok_or_else(|| invalid_parameter(unreadable_next_token_message(token)))?,
            ),
        };

        // "The maximum number of data points to return" — the page size, which the
        // model already bounds to 1..21600.
        let max_results =
            usize::try_from(input.max_results.unwrap_or(DEFAULT_MAX_RESULTS).max(1)).unwrap_or(1);

        let state = crate::state::service_state(&*self.engine).ok_or_else(|| {
            ListInsightsMetricDataErrorModeled::UnsupportedOperationException(
                UnsupportedOperationException {
                    message: Some(
                        "ListInsightsMetricData needs the CloudTrail trail registry, which \
                         this engine does not carry"
                            .to_string(),
                    ),
                },
            )
        })?;

        // `TrailName` is "the Amazon Resource Name(ARN) or name of the trail", read
        // the way every trail operation reads one.
        let trail_arn = match input.trail_name.as_deref() {
            None => None,
            Some(identifier) => {
                let store = state.lock();
                let resolved = store.resolve(identifier, &crate::state::request_region(ctx.parts()));
                // This operation models no `CloudTrailARNInvalidException`, so a
                // malformed ARN and a malformed name are both refused with the one
                // name error it does model.
                let record = resolved.map_err(|rejection| {
                    ListInsightsMetricDataErrorModeled::InvalidTrailNameException(
                        InvalidTrailNameException {
                            message: Some(rejection.message()),
                        },
                    )
                })?;
                // A well-formed identifier naming no trail here names no series
                // either, so the request is refused rather than answered with an
                // empty one a caller cannot tell from a quiet trail.
                let record = record.ok_or_else(|| {
                    invalid_parameter(unresolvable_trail_name_message(identifier))
                })?;
                Some(record.trail_arn.clone())
            }
        };

        // What this series measured, by the epoch second of the period it was
        // measured in.
        //
        // CloudTrail reports an Insights metric over the Insights events it generated
        // out of the API traffic it observed on a trail logging management or data
        // events. Nothing in this emulator observes that traffic and no operation
        // records an Insights event, so no period of any series carries a
        // measurement — which is what makes the `NonZeroData` page below empty.
        let measured: ::std::collections::BTreeMap<i64, f64> =
            ::std::collections::BTreeMap::new();

        // The data points, on multiples of `period` since the epoch — so one instant
        // falls in the same data point whatever window asks about it — reported from
        // the first point at or after the window's start, or from where the previous
        // page stopped.
        let aligned = start.div_euclid(period).saturating_mul(period);
        let first = if aligned == start {
            aligned
        } else {
            aligned.saturating_add(period)
        };
        let begin = resume.map_or(first, |resume| resume.max(first));
        let fill_with_zeros = input.data_type.as_deref() == Some(DATA_TYPE_FILL_WITH_ZEROS);
        let mut timestamps = Vec::new();
        let mut values = Vec::new();
        let mut next_token = None;
        if fill_with_zeros {
            // "FillWithZeros": every period in the window, carrying what it measured
            // and a zero where it measured nothing. The walk is over the window's
            // periods, and every one of them is a data point, so `MaxResults` bounds
            // it however wide the window is.
            let mut at = begin;
            while at < end {
                if timestamps.len() == max_results {
                    // One data point past a full page: report where to resume rather
                    // than carrying it.
                    next_token = Some(at.to_string());
                    break;
                }
                timestamps.push(::aws_smithy_types::DateTime::from_secs(at));
                values.push(measured.get(&at).copied().unwrap_or(0.0));
                at = at.saturating_add(period);
            }
        } else {
            // "NonZeroData", the default: only the periods that measured something.
            // The walk is over the MEASUREMENTS rather than over the window's
            // periods, so what this costs is bounded by what was recorded and not by
            // how wide a window the caller asks about.
            for (at, value) in measured.range(begin..end) {
                if *value == 0.0 {
                    continue;
                }
                if timestamps.len() == max_results {
                    next_token = Some(at.to_string());
                    break;
                }
                timestamps.push(::aws_smithy_types::DateTime::from_secs(*at));
                values.push(*value);
            }
        }

        Ok(ListInsightsMetricDataOutput {
            trail_arn,
            event_source: Some(input.event_source),
            event_name: Some(input.event_name),
            insight_type: Some(input.insight_type),
            error_code,
            // "The number of values is equal to the number of timestamps": the two
            // lists are built together, point by point, and both are reported even
            // when the window holds no data point.
            timestamps: Some(timestamps),
            values: Some(values),
            next_token,
        })
    }
}
