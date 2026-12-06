// SPDX-License-Identifier: CC0-1.0

//! The Lambda DATA SOURCE a `LAMBDA()` call of a metric math expression reads from: the
//! connector function it names, invoked with a `GetMetricData` event, and what it answered
//! turned into the series the expression computes over.
//!
//! "A math expression can use the `Id` of the other metrics or queries to refer to those
//! metrics" (`MetricDataQuery$Expression`) — a data-source call refers to no query of the
//! request at all: it names a Lambda FUNCTION, which is asked for the series itself. So the
//! call's series are not computed from anything this store holds; they are what the connector
//! returned for the window and granularity the query asked over, and a connector that answered
//! nothing answers with no series rather than with values nothing produced.
//!
//! What it returned is reported on the GRID the query asks over and on no other instant
//! ([`align`]): a point of the connector's answer that is no slot of that grid is no datapoint
//! of the series the query asked for, so it is dropped and the answer SAYS that points were
//! dropped rather than reporting a shorter series with nothing said about it.
//!
//! What a connector answers is one of three things, and each is reported as what it is:
//!
//! * `MetricDataResults` — the series, reported under the query that called it;
//! * an `Error` whose `Code` is [`VALIDATION_ERROR_CODE`] — the connector REFUSING the request,
//!   which refuses the whole call in the connector's own words;
//! * any other `Error` — a failure of this one result, whose `Code` is TRANSLATED into the
//!   modelled status it names ([`TRANSLATED_STATUSES`]), else into `InternalError`, and reported
//!   with no values, the connector's own pair relayed and this service's own note about the
//!   status it translated that error into ([`translation_note`]);
//! * anything else, including a handler that raised — a failure of this one result, reported as
//!   the modelled `InternalError` status with no values.
//!
//! The invocation is a call on another service's resource, so it is admitted by that resource's
//! own policy: a connector whose resource-based policy does not grant
//! [`DATA_SOURCE_PRINCIPAL`] the invocation is NOT invoked, and the result reports the modelled
//! `Forbidden` status. AWS Lambda is reached the way every other service is reached from here —
//! over the AWS SDK driven on the in-process callback — through the one client construction
//! this service's Lambda hops share ([`super::alarm_actions::lambda_actions`]).

use ::serde_json::{json, Value};

use super::metric_math::{DataSourceArgument, DataSourceCall, MathSeries};

/// The principal CloudWatch invokes a metric data source as, which is what a grant on the
/// connector has to name ("add a resource-based policy to the Lambda function that allows the
/// CloudWatch data source principal to invoke it").
pub const DATA_SOURCE_PRINCIPAL: &str = "lambda.datasource.cloudwatch.amazonaws.com";

/// The `EventType` of the event a connector is asked for data with.
const GET_METRIC_DATA_EVENT: &str = "GetMetricData";

/// The `Code` a connector reports a request it REFUSES under, as opposed to a failure of its
/// own: the whole `GetMetricData` call is refused in the message beside it.
const VALIDATION_ERROR_CODE: &str = "Validation";

/// The modelled status a result carries when the connector could not be invoked at all for want
/// of a grant: one of `StatusCode`'s values.
const FORBIDDEN_STATUS: &str = "Forbidden";

/// The modelled status a result carries when the connector failed: "InternalError indicates
/// that an error occurred" (`MetricDataResult$StatusCode`).
const INTERNAL_ERROR_STATUS: &str = "InternalError";

/// The status a connector's own result states when everything it asked for was returned.
const COMPLETE_STATUS: &str = "Complete";

/// The modelled status a result carries when only part of the requested range came back:
/// "PartialData means that an incomplete set of data points were returned"
/// (`MetricDataResult$StatusCode`).
const PARTIAL_DATA_STATUS: &str = "PartialData";

/// The statuses a connector's own error `Code` is TRANSLATED into when it names one of them:
/// the modelled `StatusCode` values [Complete, InternalError, PartialData, Forbidden] less
/// `Complete`, which no error is — an error reports that something the query asked for did not
/// come back. A code naming none of them is the connector's own fault code rather than a status,
/// and the result reports it as [`INTERNAL_ERROR_STATUS`].
const TRANSLATED_STATUSES: [&str; 3] =
    [INTERNAL_ERROR_STATUS, PARTIAL_DATA_STATUS, FORBIDDEN_STATUS];

/// The `Code` of a note this service adds about the data-source FUNCTION's answer: the status
/// a connector's error was relayed as, and the points of its answer this query could not
/// report — the entries that attribute what the result says to the connector rather than to
/// CloudWatch, which is what a client reading `Messages` to tell WHY a series came back short
/// distinguishes the two by.
const TRANSLATION_NOTE_CODE: &str = "Lambda";

/// What the answer says when the connector returned points that are not datapoints of the
/// series this query asked for.
///
/// AWS's own wording for this note, which a client reads off `MetricDataResult$Messages` ("a
/// list of messages with additional information about the data returned") beside the series it
/// is about: its text is FIXED — WHICH points were dropped is read off the series itself — so
/// it carries no variable part to fill from the request or from this store.
const DROPPED_POINTS_MESSAGE: &str = "One or more data points were dropped from the time series \
     returned by the Lambda function as not aligned with request range and period";

/// How many series ONE data source's answer contributes at most: the same 500 series an
/// expression's value may hold ("can retrieve as many as 500 different metrics in a single
/// request", `GetMetricData`), which is what every other many-series value of this language is
/// bounded by.
///
/// A connector may answer with any number of results, and every result becomes a series that the
/// response then reports, so what it answers is bounded HERE, as it is read, rather than after
/// the expression has been evaluated over it.
const MAX_SOURCE_SERIES: usize = 500;

/// How many messages ONE data source's answer contributes at most.
///
/// What the source SAID about its answer is reported on the query's result, so the account is
/// bounded the way every other caller-driven list of this handler is: a connector answering a
/// message per result cannot make the response grow with the number of results it returned. A
/// handful is what an account of one answer takes; the rest are left unread.
const MAX_SOURCE_MESSAGES: usize = 8;

/// What one data-source call came to.
#[derive(Debug, Clone)]
pub enum DataSourceOutcome {
    /// The connector answered: the series to compute over, and the status its results carry
    /// when that is not the one the request's own progress gives.
    Answered(DataSourceAnswer),
    /// The connector REFUSED the request, in the message it refused it with — which is what the
    /// whole call is refused with.
    Refused(String),
}

/// What a connector answered with.
#[derive(Debug, Clone, Default)]
pub struct DataSourceAnswer {
    /// The series it returned, in the order it returned them.
    pub series: Vec<MathSeries>,
    /// The modelled `StatusCode` the results of this call carry, when the connector reported
    /// one other than `Complete` or could not be invoked at all.
    pub status: Option<String>,
    /// What the connector SAID about its answer, each a `(Code, Value)` pair as `MessageData`
    /// carries one: the error it reported instead of data, and whatever messages it reported
    /// beside its own results — "a list of messages with additional information about the data
    /// returned" (`MetricDataResult$Messages`), which is the member such an account belongs on.
    pub messages: Vec<(String, String)>,
}

/// The series the connector `call` names answers with over `window` at `period`, or the refusal
/// it answered the request with.
pub async fn answer(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    call: &DataSourceCall,
    window: (f64, f64),
    period: f64,
) -> DataSourceOutcome {
    let client = super::alarm_actions::lambda_actions::lambda_client(callback, region);
    if !invocation_allowed(&client, &call.function).await {
        return DataSourceOutcome::Answered(DataSourceAnswer {
            series: Vec::new(),
            status: Some(FORBIDDEN_STATUS.to_string()),
            messages: Vec::new(),
        });
    }
    let event = event(call, window, period).to_string();
    let answered = client
        .invoke()
        .function_name(&call.function)
        .invocation_type(::aws_sdk_lambda::types::InvocationType::RequestResponse)
        .payload(::aws_smithy_types::Blob::new(event.into_bytes()))
        .send()
        .await;
    let answered = match answered {
        Ok(answered) => answered,
        Err(error) => {
            ::tracing::warn!(
                function = %call.function,
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "this data source's connector did not answer, so its result reports the failure"
            );
            return failed();
        }
    };
    // "FunctionError — If present, indicates that an error occurred in the function"
    // (`Invoke`) — a handler that raised produced no data, which is this result's own failure
    // rather than a refusal of the request.
    if answered.function_error().is_some() {
        return failed();
    }
    let Some(document) = answered
        .payload()
        .map(|payload| payload.as_ref())
        .and_then(|bytes| ::serde_json::from_slice::<Value>(bytes).ok())
    else {
        return failed();
    };
    match read(&document) {
        // What the connector answered is reported on the GRID this query asks over, so the
        // series a client reads back are datapoints of the window and granularity it asked for.
        DataSourceOutcome::Answered(mut answered) => {
            align(&mut answered, window, period);
            DataSourceOutcome::Answered(answered)
        }
        refused @ DataSourceOutcome::Refused(_) => refused,
    }
}

/// Map what the connector answered onto the GRID the query asks over: the `period`-wide slots
/// of `window`, laid from the instant the requested range rounds onto
/// ([`super::rounded_start`]) — the one grid every reader of a series in this service lays over
/// a range.
///
/// A data source answers with the SERIES itself rather than with observations this service
/// aggregates ("the number of timestamps always matches the number of values",
/// `MetricDataResult$Timestamps`), so a point it returned is a datapoint of the answer only
/// where it falls ON one of those slots: a point outside the range, one between two slots and a
/// second point for a slot already answered are none of the series this query asked for and are
/// DROPPED. An answer that lost any of them says so ([`DROPPED_POINTS_MESSAGE`]), so a client
/// reading back fewer points than its connector returned learns why rather than reading a
/// shorter series with nothing said about it.
fn align(answer: &mut DataSourceAnswer, window: (f64, f64), period: f64) {
    let Some(grid) = grid(window, period) else {
        return;
    };
    let mut dropped = false;
    for series in &mut answer.series {
        let mut kept: Vec<(f64, f64)> = Vec::with_capacity(series.points.len());
        let mut answered: ::std::collections::BTreeSet<i64> = ::std::collections::BTreeSet::new();
        for (at, value) in ::std::mem::take(&mut series.points) {
            // The SLOT decides it rather than the instant: two instants that resolve to one
            // slot are one datapoint of the grid, so the second of them is a point for a slot
            // already answered however it was written — and the slots answered so far are
            // remembered rather than compared against the previous point alone, because
            // nothing obliges a connector to return its points in order.
            let Some(slot) = slot_of(at, grid, period, window.1) else {
                dropped = true;
                continue;
            };
            if !answered.insert(slot) {
                dropped = true;
                continue;
            }
            kept.push((at, value));
        }
        series.points = kept;
    }
    if dropped {
        // Reported whatever else the answer said, so the bound on one answer's account is kept
        // by leaving room for the note rather than by dropping it.
        answer
            .messages
            .truncate(MAX_SOURCE_MESSAGES.saturating_sub(1));
        answer.messages.push((
            TRANSLATION_NOTE_CODE.to_string(),
            DROPPED_POINTS_MESSAGE.to_string(),
        ));
    }
}

/// Where the grid of `window` at `period` is laid FROM, or `None` for a window and a
/// granularity that define no grid at all — which the request boundary has already refused
/// before any call reaches here, so no answer is mapped onto a grid that does not exist.
fn grid(window: (f64, f64), period: f64) -> Option<f64> {
    if !period.is_finite() || period <= 0.0 || !window.0.is_finite() || !window.1.is_finite() {
        return None;
    }
    #[allow(clippy::cast_possible_truncation)]
    let whole = period.trunc().min(f64::from(i32::MAX)) as i32;
    Some(super::rounded_start(window.0, whole, super::now_secs()))
}

/// WHICH slot of the grid `at` is, or `None` for an instant that is no slot of it at all: one
/// outside the window the grid covers, and one that falls between two slots.
fn slot_of(at: f64, grid: f64, period: f64, end: f64) -> Option<i64> {
    if !at.is_finite() || at < grid || at >= end {
        return None;
    }
    let slots = ((at - grid) / period).round();
    // An instant is a slot of the grid only where it IS one: the alignment is judged to well
    // inside one second, the resolution a time stamp of a series carries.
    if (grid + slots * period - at).abs() > SLOT_TOLERANCE_SECS {
        return None;
    }
    #[allow(clippy::cast_possible_truncation)]
    let index = slots.clamp(0.0, i64::MAX as f64) as i64;
    Some(index)
}

/// How far from a slot an instant may be and still BE that slot: a tolerance for the rounding
/// of the arithmetic above alone, far below the one-second resolution a time stamp carries.
const SLOT_TOLERANCE_SECS: f64 = 1e-6;

/// What the connector's answer SAYS: its results, its refusal, or a failure of its own.
fn read(document: &Value) -> DataSourceOutcome {
    // A connector REFUSING the request says so under `Error` with the code `Validation`, and
    // that governs the whole call whatever else it answered: the request is refused in its
    // words.
    let error = document.get("Error").filter(|error| !error.is_null());
    let error = error.map(|error| {
        (
            error
                .get("Code")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            error
                .get("Value")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        )
    });
    if let Some((code, value)) = &error {
        if code.eq_ignore_ascii_case(VALIDATION_ERROR_CODE) {
            return DataSourceOutcome::Refused(value.clone());
        }
    }
    let results = document
        .get("MetricDataResults")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    // What one answer contributes is bounded as it is READ: a connector returns as many results
    // as it likes, and each becomes a series this response reports
    // ([`MAX_SOURCE_SERIES`], [`MAX_SOURCE_MESSAGES`]).
    let results = results.get(..results.len().min(MAX_SOURCE_SERIES)).unwrap_or_default();
    let mut series = Vec::with_capacity(results.len());
    let mut status = None;
    let mut messages = Vec::new();
    for result in results {
        // A result the connector itself marks with a status other than `Complete` carries that
        // status through to the caller: it is the data source's account of its own answer.
        if let Some(reported) = result.get("StatusCode").and_then(Value::as_str) {
            if !reported.eq_ignore_ascii_case(COMPLETE_STATUS) {
                status = Some(reported.to_string());
            }
        }
        // And whatever it SAID beside that result travels with it, since that member means the
        // same thing on the answer as it does on the connector's own result.
        if messages.len() < MAX_SOURCE_MESSAGES {
            messages.extend(result_messages(result));
            messages.truncate(MAX_SOURCE_MESSAGES);
        }
        series.push(MathSeries::new(
            result
                .get("Label")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            points(result),
        ));
    }
    // Any other error code is the connector FAILING rather than refusing: what it answered is
    // reported as it stands, under the status that error TRANSLATES to, and what it SAID about
    // the failure travels with it — an `Error` and a result's message are both the
    // `(Code, Value)` pair `MessageData` carries, so the data source's own account is reported in
    // its own words rather than replaced by one this service made up — BESIDE this service's own
    // note naming the status it translated that error into, which is the entry attributing the
    // status to the connector rather than to CloudWatch.
    if let Some((code, value)) = error {
        let translated = translated_status(&code);
        status = Some(translated.to_string());
        // Both the relayed pair and the note are reported whatever else the answer said, so the
        // bound on one answer's account is kept by leaving room for them rather than by dropping
        // them.
        messages.truncate(MAX_SOURCE_MESSAGES.saturating_sub(2));
        messages.push((code, value));
        messages.push(translation_note(translated));
    }
    DataSourceOutcome::Answered(DataSourceAnswer {
        series,
        status,
        messages,
    })
}

/// The modelled `StatusCode` a connector's error `Code` is reported as: the status it names,
/// spelled the way the enum spells it, else `InternalError` for a fault code of the connector's
/// own ([`TRANSLATED_STATUSES`]).
fn translated_status(code: &str) -> &'static str {
    TRANSLATED_STATUSES
        .into_iter()
        .find(|status| status.eq_ignore_ascii_case(code))
        .unwrap_or(INTERNAL_ERROR_STATUS)
}

/// This service's own note about a connector error it translated: the `(Code, Value)` pair that
/// states which status the data-source function's answer was reported as, whose only variable
/// part is that status.
fn translation_note(status: &str) -> (String, String) {
    (
        TRANSLATION_NOTE_CODE.to_string(),
        format!("The Lambda function returned StatusCode '{status}'"),
    )
}

/// The `(Code, Value)` pairs one of the connector's results reports beside its data.
fn result_messages(result: &Value) -> Vec<(String, String)> {
    result
        .get("Messages")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|message| {
            (
                message
                    .get("Code")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                message
                    .get("Value")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect()
}

/// The points one of the connector's results carries: its time stamps paired with its values,
/// oldest first.
///
/// "The number of timestamps always matches the number of values and the value for
/// Timestamps[x] is Values[x]" (`MetricDataResult$Timestamps`) — so the two lists are read in
/// step, and a position either list does not carry is no datapoint.
fn points(result: &Value) -> Vec<(f64, f64)> {
    let timestamps = result
        .get("Timestamps")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let values = result
        .get("Values")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut points: Vec<(f64, f64)> = Vec::with_capacity(timestamps.len().min(values.len()));
    for (timestamp, value) in timestamps.iter().zip(values) {
        let Some(at) = instant(timestamp) else {
            continue;
        };
        let Some(value) = value.as_f64().filter(|value| value.is_finite()) else {
            continue;
        };
        points.push((at, value));
    }
    points.sort_by(|left, right| left.0.total_cmp(&right.0));
    points
}

/// One instant of a connector's result, in epoch seconds: a number of seconds, or a date and
/// time written the way the modelled timestamp type renders one.
///
/// Both are read by that type's own reader, so an instant this service would render and one a
/// connector wrote are read by one implementation.
fn instant(timestamp: &Value) -> Option<f64> {
    if let Some(seconds) = timestamp.as_f64() {
        return seconds.is_finite().then_some(seconds);
    }
    ::aws_smithy_types::DateTime::from_str(
        timestamp.as_str()?,
        ::aws_smithy_types::date_time::Format::DateTime,
    )
    .ok()
    .map(|at| super::from_timestamp(&at))
}

/// The event a connector is asked for data with.
///
/// "EventType" says what is being asked of the connector, and the request itself carries the
/// window and the granularity the query asked over together with the arguments the call passed,
/// which is everything a connector needs to answer a series for it.
fn event(call: &DataSourceCall, window: (f64, f64), period: f64) -> Value {
    let arguments: Vec<Value> = call
        .arguments
        .iter()
        .map(|argument| match argument {
            DataSourceArgument::Text(text) => json!(text),
            DataSourceArgument::Number(number) => json!(number),
        })
        .collect();
    json!({
        "EventType": GET_METRIC_DATA_EVENT,
        "GetMetricDataRequest": {
            "StartTime": whole_seconds(window.0),
            "EndTime": whole_seconds(window.1),
            "Period": whole_seconds(period),
            "Arguments": arguments,
        },
    })
}

/// One instant or span as the event states it: whole seconds, which is the unit a connector
/// reads a window and a period in.
#[allow(clippy::cast_possible_truncation)]
fn whole_seconds(seconds: f64) -> i64 {
    if seconds.is_finite() {
        seconds.trunc() as i64
    } else {
        0
    }
}

/// The outcome of a connector that produced no data of its own: the modelled `InternalError`
/// status, with no series at all and nothing said about it — the connector answered nothing to
/// report.
fn failed() -> DataSourceOutcome {
    DataSourceOutcome::Answered(DataSourceAnswer {
        series: Vec::new(),
        status: Some(INTERNAL_ERROR_STATUS.to_string()),
        messages: Vec::new(),
    })
}

/// Every spelling of the principal CloudWatch invokes a metric data source as.
///
/// A client grants the invocation to the principal AWS documents for a data source
/// ([`DATA_SOURCE_PRINCIPAL`]); the service's own principal is the other spelling of the same
/// caller, and a policy written with either names this service. Both are passed as the calling
/// principal's spellings, exactly as an alarm action's invocation passes both of its own
/// ([`super::alarm_actions::lambda_actions`]).
const DATA_SOURCE_PRINCIPALS: [&str; 2] = [
    DATA_SOURCE_PRINCIPAL,
    super::alarm_actions::CLOUDWATCH_SERVICE_PRINCIPAL,
];

/// The condition key naming the ACCOUNT a cross-service invocation came from — the account
/// whose CloudWatch is reading the data source — which is what a grant for a service principal
/// is scoped by.
const SOURCE_ACCOUNT_CONDITION_KEY: &str = "aws:SourceAccount";

/// Whether the connector `function` admits this invocation: the ordinary IAM question — may
/// this principal perform this action on this resource? — answered by the shared evaluation of
/// policy documents over the document the function itself reports, exactly as every other hop
/// onto a function of this service is
/// ([`super::alarm_actions::lambda_actions::invoke_refusal`]).
///
/// The resource the decision is about is the function's OWN ARN, which is what a statement of
/// its policy names — so a call that names the connector by its short name is decided about the
/// same resource as one that names it by ARN. The request carries the key such a grant scopes
/// its statement by — the account the read is answered for — so a statement conditioned on it
/// is decided rather than left undecided. A function that answers neither read leaves the
/// decision to the invocation, which then reports whatever that service answers.
async fn invocation_allowed(client: &::aws_sdk_lambda::Client, function: &str) -> bool {
    let Some(policy) = super::alarm_actions::lambda_actions::function_policy(client, function).await
    else {
        return true;
    };
    let Some(arn) = function_arn(client, function).await else {
        return true;
    };
    let principals: Vec<String> = DATA_SOURCE_PRINCIPALS
        .iter()
        .map(|principal| (*principal).to_string())
        .collect();
    let context = vec![(
        SOURCE_ACCOUNT_CONDITION_KEY.to_string(),
        ::emulator_server::emulator_account_id().to_string(),
    )];
    let request = ::service_common::iam_authorization::Request::new(
        super::alarm_actions::lambda_actions::INVOKE_FUNCTION_ACTION,
        &arn,
        &principals,
    )
    .with_context(&context);
    policy.as_deref().is_some_and(|policy| {
        ::service_common::iam_authorization::resource_decision(policy, &request)
            == ::service_common::iam_authorization::Decision::Allowed
    })
}

/// The ARN of the function `named`, as AWS Lambda itself reports it, or `None` for a name it
/// resolves nothing for.
async fn function_arn(client: &::aws_sdk_lambda::Client, named: &str) -> Option<String> {
    if ::service_common::arn::parse(named).is_some() {
        return Some(named.to_string());
    }
    client
        .get_function_configuration()
        .function_name(named)
        .send()
        .await
        .ok()?
        .function_arn()
        .map(ToString::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a connector's answer is read as: results become series, a `Validation` error refuses
    /// the request, and every other error is this result's own failure, reported under the status
    /// its code translates to, in the words the connector used beside this service's own note
    /// naming that status.
    #[test]
    fn a_connectors_answer_is_read_as_what_it_says() {
        for (case, document, expected) in [
            (
                "one result with two points",
                json!({"MetricDataResults": [{
                    "StatusCode": "Complete",
                    "Label": "loadtest",
                    "Timestamps": [60, 120],
                    "Values": [1.5, 2.5],
                }]}),
                Ok((
                    vec![("loadtest".to_string(), vec![(60.0, 1.5), (120.0, 2.5)])],
                    None,
                    Vec::new(),
                )),
            ),
            (
                "time stamps written as instants, oldest last",
                json!({"MetricDataResults": [{
                    "Label": "orders",
                    "Timestamps": ["1970-01-01T00:02:00Z", "1970-01-01T00:01:00Z"],
                    "Values": [2.0, 1.0],
                }]}),
                Ok((
                    vec![("orders".to_string(), vec![(60.0, 1.0), (120.0, 2.0)])],
                    None,
                    Vec::new(),
                )),
            ),
            (
                "a result the connector marks itself, with a message of its own",
                json!({"MetricDataResults": [{
                    "StatusCode": "PartialData",
                    "Label": "partial",
                    "Timestamps": [60],
                    "Values": [7.0],
                    "Messages": [{"Code": "Throttled", "Value": "the source is busy"}],
                }]}),
                Ok((
                    vec![("partial".to_string(), vec![(60.0, 7.0)])],
                    Some("PartialData".to_string()),
                    vec![("Throttled".to_string(), "the source is busy".to_string())],
                )),
            ),
            (
                "a connector refusing the request",
                json!({"Error": {"Code": "Validation", "Value": "unknown dataset"}}),
                Err("unknown dataset".to_string()),
            ),
            (
                "a connector reporting a failure of its own",
                json!({"Error": {"Code": "Internal", "Value": "the backend is down"}}),
                Ok((
                    Vec::new(),
                    Some(INTERNAL_ERROR_STATUS.to_string()),
                    vec![
                        ("Internal".to_string(), "the backend is down".to_string()),
                        (
                            "Lambda".to_string(),
                            "The Lambda function returned StatusCode 'InternalError'".to_string(),
                        ),
                    ],
                )),
            ),
            (
                // A code that NAMES one of the modelled statuses is reported as that status,
                // whatever case the connector spelled it in, and the note names the status the
                // error was translated into.
                "a connector reporting a refusal of its own source",
                json!({"Error": {"Code": "forbidden", "Value": "the store said no"}}),
                Ok((
                    Vec::new(),
                    Some(FORBIDDEN_STATUS.to_string()),
                    vec![
                        ("forbidden".to_string(), "the store said no".to_string()),
                        (
                            "Lambda".to_string(),
                            "The Lambda function returned StatusCode 'Forbidden'".to_string(),
                        ),
                    ],
                )),
            ),
            (
                "a connector reporting that part of the range came back",
                json!({"Error": {"Code": "PartialData", "Value": "only one window is held"}}),
                Ok((
                    Vec::new(),
                    Some(PARTIAL_DATA_STATUS.to_string()),
                    vec![
                        (
                            "PartialData".to_string(),
                            "only one window is held".to_string(),
                        ),
                        (
                            "Lambda".to_string(),
                            "The Lambda function returned StatusCode 'PartialData'".to_string(),
                        ),
                    ],
                )),
            ),
            (
                // `Complete` is no account of a failure, so an error carrying it is the
                // connector's own fault code like any other.
                "an error whose code is the complete status",
                json!({"Error": {"Code": "Complete", "Value": "nothing came back"}}),
                Ok((
                    Vec::new(),
                    Some(INTERNAL_ERROR_STATUS.to_string()),
                    vec![
                        ("Complete".to_string(), "nothing came back".to_string()),
                        (
                            "Lambda".to_string(),
                            "The Lambda function returned StatusCode 'InternalError'".to_string(),
                        ),
                    ],
                )),
            ),
            (
                "an answer carrying nothing at all",
                json!({}),
                Ok((Vec::new(), None, Vec::new())),
            ),
        ] {
            let found = match read(&document) {
                DataSourceOutcome::Refused(message) => Err(message),
                DataSourceOutcome::Answered(answer) => Ok((
                    answer
                        .series
                        .iter()
                        .map(|series| (series.label.clone(), series.points.clone()))
                        .collect::<Vec<_>>(),
                    answer.status,
                    answer.messages,
                )),
            };
            assert_eq!(
                found, expected,
                "case {case:?}: expected {expected:?}, got {found:?}"
            );
        }
    }

    /// The event a connector is handed: the window and granularity of the query, and the
    /// arguments the call passed after the function's name.
    #[test]
    fn the_event_carries_the_window_and_the_calls_arguments() {
        let call = DataSourceCall {
            function: "connector".to_string(),
            arguments: vec![
                DataSourceArgument::Text("loadtest".to_string()),
                DataSourceArgument::Number(3.0),
            ],
        };
        let event = event(&call, (60.0, 180.0), 60.0);
        let expected = json!({
            "EventType": "GetMetricData",
            "GetMetricDataRequest": {
                "StartTime": 60,
                "EndTime": 180,
                "Period": 60,
                "Arguments": ["loadtest", 3.0],
            },
        });
        assert_eq!(
            event, expected,
            "expected the event to be {expected}, got {event}"
        );
    }
}
