// SPDX-License-Identifier: CC0-1.0

//! The `AWS/DynamoDB` `UserErrors` series this service publishes for each request it refuses
//! for the CALLER's own fault, counted for the account and Region rather than for any one
//! table.
//!
//! # What the series is
//!
//! "Requests to DynamoDB or Amazon DynamoDB Streams that generate an HTTP 400 status code
//! during the specified time period. This usually indicates a client-side error, such as an
//! invalid combination of parameters, an attempt to update a nonexistent table, or an
//! incorrect request signature" (Amazon CloudWatch metrics for DynamoDB). So the figure is a
//! count of REQUESTS, one per refusal, and a `Sum` over a window is how many such refusals
//! that window held — which is the standard signal a client's error rate is alarmed on.
//!
//! "UserErrors represents the aggregate of HTTP 400 errors for DynamoDB or Amazon DynamoDB
//! Streams requests for the current AWS Region and the current account": the series is the
//! ACCOUNT's, so it carries NO dimensions at all — not the table a request named, and not the
//! operation it was made with. A metric "is uniquely defined by a name, a namespace, and zero
//! or more dimensions", so this one is published under the empty dimension set and a read of it
//! under any dimension finds no datapoints.
//!
//! Which refusals contribute is decided by what the endpoint ANSWERED, not by which
//! operation was named: a request the endpoint's gates refused ahead of every operation and
//! one an operation refused for the resource or the values it named are both requests this
//! endpoint refused for the caller's own fault, and each contributes one. A request SERVED —
//! whatever it then reports in band — contributes nothing, which is what lets a client read
//! its own error rate off this family.
//!
//! The count is taken on the path that SERVES the request, where the caller's credential has
//! already been verified. A request refused before that — one naming a target this endpoint
//! binds nothing for, answered by the routing seam ahead of any operation
//! ([`super::EmulatedService::override_routing_error`]) — is answered by a render that
//! touches no state at all, so it contributes nothing: a series an unverified caller could
//! append to is one anybody who can reach the port could drive another service's alarms
//! with.
//!
//! Two refusals of that class are counted in a series of their own instead, so neither is
//! counted twice: a request a throughput ceiling turned down, which is what
//! `ThrottledRequests` is over ([`super::throttled_request_metrics`]), and a write whose
//! condition was not met, which is what `ConditionalCheckFailedRequests` is over
//! ([`crate::state::request_outcome_metrics`]).
//!
//! # Where the datapoints go
//!
//! Into the CloudWatch emulator's own metric store, the same store `ListMetrics`,
//! `GetMetricStatistics`, `GetMetricData` and the alarm evaluation read, reached through the
//! shared engine. Nothing here fails a request: a CloudWatch store this engine does not hold,
//! or one at capacity, drops the observation and the request is answered as it was.

use std::time::{SystemTime, UNIX_EPOCH};

use ::service_com_amazonaws_cloudwatch_graniteserviceversion20100801 as cloudwatch;
use aws_smithy_runtime_api::http::Response as RtResponse;
use serde_json::Value;

/// The namespace Amazon DynamoDB publishes its own metrics under.
const NAMESPACE: &str = "AWS/DynamoDB";

/// The metric that counts the requests this endpoint refused for the caller's own fault.
const USER_ERRORS: &str = "UserErrors";

/// The unit a count is published in: the `StandardUnit` value for a plain tally.
const COUNT_UNIT: &str = "Count";

/// The storage resolution a standard-resolution metric is published at, in seconds — which is
/// what `PutMetricData` stores for a publisher that names no `StorageResolution`.
const STANDARD_STORAGE_RESOLUTION_SECONDS: i32 = 60;

/// What one refusal contributes: it was one request.
const ONE_REQUEST: f64 = 1.0;

/// The status this family is over: "requests to DynamoDB or Amazon DynamoDB Streams that
/// generate an HTTP 400 status code". Every refusal this endpoint words for a fault in the
/// request is answered with it, whichever layer decided it, so the status is what identifies
/// one.
const USER_ERROR_STATUS: u16 = 400;

/// The member an error body carries its class in, as this service's protocol renders it.
const ERROR_TYPE_MEMBER: &str = "__type";

/// The error class a refusal DynamoDB reports in `ConditionalCheckFailedRequests` names itself
/// by — a write whose condition the stored item did not meet, counted in that family instead
/// ([`crate::state::request_outcome_metrics`]).
const CONDITIONAL_CHECK_REFUSAL: &str = "ConditionalCheckFailedException";

/// The error class a REFUSAL names itself by, read off the rendered body the way a client
/// reads it: the last field of the `__type` this protocol reports, which carries the shape's
/// namespace before it.
///
/// Shared with the throttled family, which identifies its own refusals the same way
/// ([`super::throttled_request_metrics`]), so the two cannot read one wire form differently.
pub(super) fn refused_code(answered: &Value) -> Option<&str> {
    answered
        .get(ERROR_TYPE_MEMBER)
        .and_then(Value::as_str)
        .and_then(|reported| reported.rsplit(['#', '/']).next())
}

/// Count one observation of `UserErrors` for a response that REFUSED its request for the
/// caller's own fault, and nothing for any other answer.
///
/// Call it with NO store lock held: it takes CloudWatch's store to append the observation. It
/// is called from the layer every answer this service SERVES passes through
/// ([`super::OperationScopedClauseForm`]), with the answer already produced, so a refusal is
/// counted as part of answering the request it refused.
pub(super) fn publish_user_error<Eng: Send + Sync + 'static>(engine: &Eng, response: &RtResponse) {
    if !counts_as_user_error(response) {
        return;
    }
    let Some(metrics) = cloudwatch::state::service_state(engine) else {
        return;
    };
    // CloudWatch holds a datapoint's instant as epoch SECONDS, which is the unit its own
    // readers window by.
    let timestamp_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |since| since.as_secs_f64());
    let key = cloudwatch::state::MetricKey {
        namespace: NAMESPACE.to_string(),
        metric_name: USER_ERRORS.to_string(),
        // The account's and the Region's own series: no dimension identifies it.
        dimensions: cloudwatch::state::DimensionSet::new(),
    };
    let datum = cloudwatch::state::StoredDatum {
        timestamp_secs,
        // One observation: this request, which this endpoint refused.
        sample_count: ONE_REQUEST,
        sum: ONE_REQUEST,
        minimum: ONE_REQUEST,
        maximum: ONE_REQUEST,
        unit: Some(COUNT_UNIT.to_string()),
        storage_resolution: STANDARD_STORAGE_RESOLUTION_SECONDS,
    };
    let mut store = metrics.lock();
    if store.append_datapoints(key, vec![datum]).is_err() {
        // The metric store holds no more series. The request itself was already answered, so
        // nothing is failed for it; the dropped observation is reported where a developer can
        // see it.
        ::tracing::warn!(
            metric = %USER_ERRORS,
            "the CloudWatch metric store is at capacity, so the request this endpoint refused \
             was not counted"
        );
    }
}

/// Whether `response` refused its request for the caller's own fault AND is not a refusal
/// DynamoDB counts in a series of its own.
fn counts_as_user_error(response: &RtResponse) -> bool {
    if response.status().as_u16() != USER_ERROR_STATUS {
        return false;
    }
    // A refusal names its class in its own body. One whose body is not a document of this
    // protocol names none, so it is counted here: it was still a request this endpoint
    // refused, and no family of its own claims it.
    let Some(answered) = response
        .body()
        .bytes()
        .and_then(|body| ::serde_json::from_slice::<Value>(body).ok())
    else {
        return true;
    };
    refused_code(&answered).is_none_or(|code| !counted_in_another_family(code))
}

/// Whether the refusal `code` is one DynamoDB counts in a counting series of its OWN: the
/// throughput family, counted in `ThrottledRequests`, and a condition that was not met,
/// counted in `ConditionalCheckFailedRequests`.
fn counted_in_another_family(code: &str) -> bool {
    code == CONDITIONAL_CHECK_REFUSAL
        || super::throttled_request_metrics::THROUGHPUT_REFUSALS.contains(&code)
}
