// SPDX-License-Identifier: CC0-1.0

//! The values this service accepts for a PARAMETER of a request, and how it words one it
//! does not accept.
//!
//! A parameter is refused as a problem in the request (the modelled `BadRequestException`,
//! HTTP 400) by the door that reads it, or — for a bound the model itself declares — by the
//! framework's validating walk before any handler runs. Either way the SENTENCE is this
//! service's own, one per class of problem:
//!
//! * a value outside the range the parameter accepts
//!   ([`invalid_parameter_range_message`], over [`request_parameter_range`]);
//! * a value that is none of those the enum the model types the member as declares
//!   ([`invalid_enum_value_message`], over [`enum_shape_of`]);
//! * a filter list that repeats a key ([`DUPLICATE_FILTER_MESSAGE`]) and a filter value
//!   longer than one may be ([`filter_value_too_long_message`]);
//!
//! each naming the member as this service names it ([`request_member_path`]). The wording
//! lives here once so the handler-raised and the framework-raised refusal of the same
//! parameter cannot drift apart (see `crate::service::invalid_parameter`).

use crate::ops::types::{
    ACCELERATION_MODE_VALUES, BILLING_TAGS_SOURCE_VALUES, COMMITMENT_VALUES,
    DESCRIBE_ENDPOINTS_MODE_VALUES, JOBS_QUERY_FILTER_KEY_VALUES, JOB_STATUS_VALUES,
    ORDER_VALUES, PRICING_PLAN_VALUES, QUEUE_LIST_BY_VALUES, QUEUE_STATUS_VALUES,
    RENEWAL_TYPE_VALUES, STATUS_UPDATE_INTERVAL_VALUES,
};

/// The request member every paged reader of this service takes its page size in, in the
/// model's wire spelling.
pub const MAX_RESULTS_MEMBER: &str = "maxResults";

/// The values that member accepts, as `(minimum, maximum)`.
///
/// The model's own bound: `MaxResults` targets `__integerMin1Max20` — `@range` min 1, max
/// 20 — on every operation of this service that declares it, which
/// `smithy_query(query="operation",operation="SearchJobs,ListJobs,StartJobsQuery",model_path="services/service-com-amazonaws-mediaconvert-mediaconvert/smithy-model/com-amazonaws-mediaconvert-mediaconvert.json")`
/// reports as `"range": {"min": 1, "max": 20}` and the `ListQueues`, `ListPresets`,
/// `ListJobTemplates` and `ListVersions` members carry the same way. `DescribeEndpoints`'
/// own member targets a bare `__integer` and documents the same window ("Optional. Max
/// number of endpoints, up to twenty, that will be returned at one time"), so it is held
/// to these bounds too.
pub const MAX_RESULTS_RANGE: (i64, i64) = (1, 20);

/// The operation whose page size the service states a different minimum for, by its
/// routing key (its operation shape name, which is also the envelope's `operation`).
pub const START_JOBS_QUERY: &str = "StartJobsQuery";

/// The values the jobs query states for its own page size, as `(minimum, maximum)`.
///
/// `StartJobsQuery$MaxResults` targets `__integerMin1Max20` like every other `MaxResults`
/// of this API, and THAT is the constraint the boundary validator enforces — so a request
/// carrying 0 is still refused, by the model's own bound, before this operation's handler
/// runs. What differs is the range this operation STATES in its refusal: it opens at zero,
/// which is recorded behaviour of this operation and of no other (the trace set's
/// `mediaconvert-jobs-query-filter-validation#task#6` answers `maxResults=21` with "Valid
/// values are from 0 to 20", where `SearchJobs` answers the same value with "from 1 to
/// 20"). So the sentence states the range the operation the caller called states, not one
/// range for the member name — and the apparent contradiction for 0 is the service's own,
/// not a defect to tidy away.
pub const JOBS_QUERY_MAX_RESULTS_RANGE: (i64, i64) = (0, 20);

/// The range the request parameter `member` accepts on the operation being served, or
/// `None` for a parameter whose values this service does not bound.
///
/// Keyed on the member as the REQUEST spells it — the wire name the refusal names — so the
/// bounds a refusal states are the bounds that parameter was checked against, whichever
/// layer did the checking, and on the operation where two operations binding the same
/// member name state different values for it ([`JOBS_QUERY_MAX_RESULTS_RANGE`]).
/// `operation` is `None` where the operation is not known, which answers the range the
/// member takes on every other operation that binds it.
///
/// Only a top-level parameter is listed: a value deep inside a job's `Settings` graph is
/// reported through the settings-validation report rather than as a parameter of the call
/// (see `crate::service::error_envelope`).
pub fn request_parameter_range(operation: Option<&str>, member: &str) -> Option<(i64, i64)> {
    match (operation, member) {
        (Some(START_JOBS_QUERY), MAX_RESULTS_MEMBER) => Some(JOBS_QUERY_MAX_RESULTS_RANGE),
        (_, MAX_RESULTS_MEMBER) => Some(MAX_RESULTS_RANGE),
        _ => None,
    }
}

/// How this service words a request parameter whose value falls outside the range it
/// accepts.
///
/// The sentence names the REQUEST MEMBER the value arrived in, in the model's wire
/// spelling, the value the request supplied, and the two bounds the parameter accepts —
/// every variable part read off the request and the service's own range, never quoted from
/// one recorded call.
pub fn invalid_parameter_range_message(member: &str, value: &str, min: i64, max: i64) -> String {
    format!("You specified an invalid value for {member}: '{value}'. Valid values are from {min} to {max}.")
}

/// How this service refuses a `FilterList` that names the same filter key more than once.
///
/// `JobsQueryFilter`: "Provide one or more JobsQueryFilter objects, each containing a Key
/// with an associated Values array" — ONE object per key, carrying that key's values in its
/// own `Values` array. A list naming a key twice asks the service to narrow by one job
/// detail under two separate filters, which it refuses rather than guessing which of them
/// to apply or merging them behind the caller's back. ENTIRELY fixed text: it states the
/// problem and the remediation and names neither the repeated key nor how often it
/// appeared, so nothing about the request appears in it.
pub const DUPLICATE_FILTER_MESSAGE: &str = "You specified the same filter multiple times, \
     which is not allowed. To resolve: Specify each filter only once and include all \
     filter values in the associated Values array. Then resubmit your request.";

/// How many characters one value of a jobs query's `FilterList` may carry.
///
/// The model's own bound: `JobsQueryFilter$Values` targets `__listOf__stringMax100`, whose
/// member is `__stringMax100` — `@length` max 100
/// (`smithy_query(query="shape",shape="__listOf__stringMax100",model_path="services/service-com-amazonaws-mediaconvert-mediaconvert/smithy-model/com-amazonaws-mediaconvert-mediaconvert.json")`).
pub const MAX_FILTER_VALUE_LENGTH: usize = 100;

/// How this service words a filter value longer than it accepts.
///
/// The sentence states the number of characters the value carried and the maximum, and
/// then the remediation; it names neither the key the value was under nor the value
/// itself, so the only variable parts are those two counts.
pub fn filter_value_too_long_message(length: usize, maximum: usize) -> String {
    format!(
        "You specified a filter value with {length} characters which exceeds the maximum \
         allowed character count of {maximum}. To resolve: Only specify filter values that \
         are {maximum}, or less, characters. Then resubmit your request."
    )
}

/// Where this service points a caller whose request it could not type-check.
///
/// The last sentence of [`invalid_enum_value_message`], as the service closes that refusal.
const API_REFERENCE_URL: &str =
    "https://docs.aws.amazon.com/mediaconvert/latest/apireference/resources.html";

/// How this service words a request member whose value is none the enum the model types
/// that member as declares.
///
/// The sentence names the REQUEST MEMBER in its wire spelling, the enum SHAPE the model
/// targets, that shape's whole value set, and the remediation — so a caller learns both
/// what the member accepts and that it may be dropped. The value the request sent appears
/// nowhere in it.
pub fn invalid_enum_value_message(member: &str, shape: &str, values: &[String]) -> String {
    let listed = values
        .iter()
        .map(|value| format!("'{value}'"))
        .collect::<Vec<String>>()
        .join(", ");
    format!(
        "You specified an invalid type for '{member}'. Replace the value with a {shape} \
         (Valid values: {listed}), or remove '{member}' (if optional), then resubmit your \
         request. For more information, see the MediaConvert API reference: \
         {API_REFERENCE_URL}"
    )
}

/// Every enum shape a REQUEST of this API carries outside a job's, template's or preset's
/// `Settings` graph, with the value set the model declares for it.
///
/// The value sets are the GENERATED ones (`crate::ops::types`), rendered from the model by
/// the build, so this catalogue cannot carry a value set the model no longer declares: it
/// names the shapes, and the model states their values. The names are the enum-typed
/// members of this service's input shapes
/// (`smithy_query(query="operation",operation="CreateJob,CreateQueue,ListQueues,ListJobs,SearchJobs,StartJobsQuery,DescribeEndpoints",model_path="services/service-com-amazonaws-mediaconvert-mediaconvert/smithy-model/com-amazonaws-mediaconvert-mediaconvert.json")`
/// and the structures they reach — `AccelerationSettings$Mode` and
/// `ReservationPlanSettings$Commitment`/`$RenewalType` among them).
///
/// A member INSIDE a settings graph is not here: a settings refusal is reported through
/// the settings-validation report rather than as a parameter of the call (see
/// `crate::service::error_envelope`).
///
/// Two shapes of this model — `PresetListBy` and `JobTemplateListBy` — declare the SAME
/// value set, so a value set does not identify either of them; they are deliberately
/// absent, and [`enum_shape_of`] answers `None` for that set rather than naming the wrong
/// shape.
const REQUEST_ENUM_SHAPES: [(&str, &[&str]); 12] = [
    ("AccelerationMode", ACCELERATION_MODE_VALUES),
    ("BillingTagsSource", BILLING_TAGS_SOURCE_VALUES),
    ("Commitment", COMMITMENT_VALUES),
    ("DescribeEndpointsMode", DESCRIBE_ENDPOINTS_MODE_VALUES),
    ("JobStatus", JOB_STATUS_VALUES),
    ("JobsQueryFilterKey", JOBS_QUERY_FILTER_KEY_VALUES),
    ("Order", ORDER_VALUES),
    ("PricingPlan", PRICING_PLAN_VALUES),
    ("QueueListBy", QUEUE_LIST_BY_VALUES),
    ("QueueStatus", QUEUE_STATUS_VALUES),
    ("RenewalType", RENEWAL_TYPE_VALUES),
    ("StatusUpdateInterval", STATUS_UPDATE_INTERVAL_VALUES),
];

/// The enum shape of this model whose value set is exactly `values`, or `None` when no
/// shape is identified by it.
///
/// The value set is what identifies the shape, because that set is what the model declares
/// for it and what a refused member's own schema carries — the member NAME does not: this
/// API binds `status` to `JobStatus` on a jobs reader and to `QueueStatus` on a queue
/// write, and `listBy` to a different shape on each listing. The comparison is by SET
/// rather than in order, because the generated constants are sorted while a member's schema
/// lists its values as the model declares them; a value set is distinct values, so equal
/// lengths and containment is set equality. `None` is the honest answer for a set no entry
/// holds or one two shapes share, and the refusal then keeps the wording of whatever layer
/// raised it.
pub fn enum_shape_of(values: &[String]) -> Option<&'static str> {
    let mut found = None;
    for (shape, declared) in REQUEST_ENUM_SHAPES {
        if declared.len() == values.len()
            && declared
                .iter()
                .all(|declared| values.iter().any(|value| value == declared))
        {
            if found.is_some() {
                return None;
            }
            found = Some(shape);
        }
    }
    found
}

/// Whether the dotted member path names one VALUE of a jobs query's filter list — the
/// member [`MAX_FILTER_VALUE_LENGTH`] bounds.
///
/// `StartJobsQuery$FilterList` is bound as `filterList`, each object's `Values` as
/// `values`, and the validating walk names a collection element by its position followed by
/// the collection step, so one value of one filter is
/// `filterList.<n>.member.values.<n>.member`.
pub fn names_a_filter_value(path: &str) -> bool {
    path.starts_with("filterList.") && path.contains(".values.")
}

/// How this service NAMES the request member a refusal is about, given the dotted path the
/// validating walk built.
///
/// The walk names a collection element by its one-based position followed by the step into
/// the collection (`filterList.1.member.key`); this service names it by its ZERO-based
/// index in brackets (`filterList.[0].key`), which is how a caller reads the array back in
/// their own request. Every other segment is the member's own wire name and is left exactly
/// as the walk spelled it, so a top-level member is unchanged.
pub fn request_member_path(path: &str) -> String {
    /// The segment the walk puts after a position to mark the step into the collection.
    const COLLECTION_STEP: &str = "member";

    let segments: Vec<&str> = path.split('.').collect();
    let mut named: Vec<String> = Vec::new();
    let mut at = 0;
    while at < segments.len() {
        let segment = segments[at];
        let position = segment
            .parse::<usize>()
            .ok()
            .filter(|_| segments.get(at + 1) == Some(&COLLECTION_STEP));
        match position {
            Some(position) => {
                named.push(format!("[{}]", position.saturating_sub(1)));
                at += 2;
            }
            None => {
                named.push(segment.to_string());
                at += 1;
            }
        }
    }
    named.join(".")
}

