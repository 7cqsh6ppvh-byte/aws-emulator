// SPDX-License-Identifier: CC0-1.0

//! Amazon EventBridge Scheduler's published default-quota catalog.

use super::*;

/// The name Amazon EventBridge Scheduler rejects throttled requests under, which is also
/// the `AWS/Usage` display name its call counts are published under.
const SCHEDULER_USAGE_SERVICE: &str = "EventBridge Scheduler";

/// The guidance sentence Amazon EventBridge Scheduler publishes on a request-rate quota it
/// will raise: how far an increase can take the rate.
///
/// SOURCE: the recorded default-quota listing of `scheduler`, which carries this sentence
/// after the class's own ([`interval_rate_description`]) on the rate rows it publishes it
/// for, and without it on the rate the service publishes no such guidance for.
const SCHEDULER_RATE_ADJUSTMENT: &str =
    "This is adjustable to tens of thousands of requests per second.";

/// One Amazon EventBridge Scheduler API REQUEST-RATE quota: `<api> request rate`, the
/// most requests to that one operation Scheduler serves per second.
///
/// Scheduler publishes a rate quota for each of its API operations, and every member
/// of such a row but the operation's own name and the value is the same across the
/// class: the `QuotaName` is the operation's name followed by `request rate`, the
/// window is one second, the usage metric is that operation's `AWS/Usage` `CallCount`
/// ([`call_count_metric`]) under the service's `AWS/Usage` display name, and the
/// `Description` is the sentence this service publishes for a request-rate quota
/// ([`interval_rate_description`]) with the operation it throttles named in it.
fn scheduler_request_rate(api_name: &str, requests_per_second: f64) -> QuotaRow {
    quota(format!("{api_name} request rate"), requests_per_second)
        .period(1, "SECOND")
        .metric(call_count_metric(SCHEDULER_USAGE_SERVICE, api_name))
        .describe(&interval_rate_description(
            SCHEDULER_USAGE_SERVICE,
            api_name,
        ))
}

/// One such rate quota that Scheduler publishes its ADJUSTMENT GUIDANCE on as well: the
/// class's sentence followed by how far an increase can take the rate.
fn scheduler_adjustable_request_rate(api_name: &str, requests_per_second: f64) -> QuotaRow {
    let described = format!(
        "{} {SCHEDULER_RATE_ADJUSTMENT}",
        interval_rate_description(SCHEDULER_USAGE_SERVICE, api_name)
    );
    scheduler_request_rate(api_name, requests_per_second).describe(&described)
}

/// One such rate quota that Scheduler publishes WITHOUT a window and WITHOUT a usage
/// metric: the class's name and sentence, and no other member.
///
/// SOURCE: the recorded default-quota listing of `scheduler`, whose rows for the
/// schedule-GROUP writes and the tagging operations carry the class's `<api> request rate`
/// name and its throttle sentence but neither a `Period` nor a `UsageMetric`, unlike the
/// rows [`scheduler_request_rate`] builds. The window and the `AWS/Usage` series are
/// published per row, so a row the listing publishes without them publishes none rather
/// than the class's.
fn scheduler_unmetered_request_rate(api_name: &str, requests_per_second: f64) -> QuotaRow {
    quota(format!("{api_name} request rate"), requests_per_second).describe(
        &interval_rate_description(SCHEDULER_USAGE_SERVICE, api_name),
    )
}

/// The `Description` Amazon EventBridge Scheduler publishes for the TAG-LISTING rate,
/// which is one of the rate rows this service words as what the operation DOES rather than
/// with the class's throttle sentence.
///
/// SOURCE: the recorded default-quota listing of `scheduler`, which carries exactly this
/// sentence under the code that rate is published on. It is therefore an EXCEPTION to the
/// rate class's wording ([`interval_rate_description`]) rather than a drift from it: this
/// row is published as the recording words it, and every rate row of the service whose
/// throttle sentence that listing carries is built by the class's constructor.
const SCHEDULER_TAG_LISTING_DESCRIPTION: &str =
    "Lists the tags associated with the Scheduler resource.";

/// The `Description` Amazon EventBridge Scheduler publishes for the TAG-WRITING rate,
/// which is worded the way the tag-listing rate above is: by what the operation does to
/// the Scheduler resource, as the recorded listing states it, rather than with the rate
/// class's throttle sentence. The three tagging rates of this service are the rows worded
/// this way.
const SCHEDULER_TAG_WRITING_DESCRIPTION: &str =
    "Assigns one or more tags (key-value pairs) to the specified Scheduler resource.";

/// The `Description` of the TAG-REMOVING rate, the counterpart of
/// [`SCHEDULER_TAG_WRITING_DESCRIPTION`].
const SCHEDULER_TAG_REMOVING_DESCRIPTION: &str =
    "Removes one or more tags from the specified Scheduler resource.";

/// The `Description` Amazon EventBridge Scheduler publishes for its INVOCATION throttle:
/// what an invocation is, what the service does with the invocations over the limit, and
/// how far the limit can be raised.
///
/// SOURCE: the recorded default-quota listing of `scheduler`, which carries exactly this
/// sentence under the code that throttle is published on. The statement that the
/// invocations over the limit are DELAYED rather than dropped is part of it: it is what
/// tells a caller the payloads still arrive.
const SCHEDULER_INVOCATION_DESCRIPTION: &str =
    "An invocation is a schedule payload being delivered to the defined target. After the \
     limit is reached, the invocations are throttled; that is, they still happen but they \
     are delayed. This is adjustable to tens of thousands of transactions per second.";

/// Amazon EventBridge Scheduler's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `scheduler` service code (the
/// "Quotas for EventBridge Scheduler" page of the Amazon EventBridge Scheduler User
/// Guide), and the recorded default-quota listing of that code for which `QuotaCode`
/// names which quota, for the rate each is published at and for the sentence published
/// under each: the account's schedule and schedule-group planes and the service's
/// invocation rate beside a per-API request rate for each
/// throttled operation, the schedule-group writes and the tagging operations among them.
/// The rest of the service's published catalog names no quota this
/// catalog can cite under the remaining codes that listing reports, so those rows are
/// left to the default-quota-set gap rather than published under a guessed binding (see
/// [`super::descriptive_quota_code`]).
pub(in crate::state) fn scheduler_quotas() -> Vec<QuotaRow> {
    vec![
        // The SCHEDULE-GROUP rate of the account's groups, published at the rate the
        // recorded listing states for it.
        scheduler_request_rate("ListScheduleGroups", 10.0).code("L-03C881B9"),
        // The schedule-GROUP WRITE rates, published at the rate the recorded listing
        // states for the group plane and without the window or the usage metric the
        // schedule rates beside them carry.
        scheduler_unmetered_request_rate("CreateScheduleGroup", 10.0).code("L-21ED5C4A"),
        scheduler_unmetered_request_rate("DeleteScheduleGroup", 10.0).code("L-4F80D7BE"),
        // The TAGGING rates, which this service publishes far below every other rate it
        // carries — one request per second each — and, like the group writes above,
        // without a window or a usage metric of their own. Both are worded the way the
        // tag-LISTING rate is: by what the operation does.
        scheduler_unmetered_request_rate("TagResource", 1.0)
            .code("L-E7A3E659")
            .describe(SCHEDULER_TAG_WRITING_DESCRIPTION),
        scheduler_unmetered_request_rate("UntagResource", 1.0)
            .code("L-44A0C1A0")
            .describe(SCHEDULER_TAG_REMOVING_DESCRIPTION),
        // The TAG-listing rate, which the service publishes far below every other rate
        // beside it and words as what the operation does rather than with the class's
        // throttle sentence.
        scheduler_request_rate("ListTagsForResource", 10.0)
            .code("L-1DC60392")
            .describe(SCHEDULER_TAG_LISTING_DESCRIPTION),
        // The DeleteSchedule rate, published at the write rate of the Create and Update
        // rows and with the adjustment guidance they carry.
        scheduler_adjustable_request_rate("DeleteSchedule", 1000.0).code("L-53944E21"),
        // The LISTING rate, which the service publishes far below the write rates beside
        // it and without the adjustment guidance they carry.
        scheduler_request_rate("ListSchedules", 50.0).code("L-66629D52"),
        scheduler_adjustable_request_rate("CreateSchedule", 5000.0).code("L-6F4B17DE"),
        // The UpdateSchedule rate, published under the name, the sentence and the rate
        // the recorded listing carries for it: the class's `<api> request rate` name,
        // and the guidance sentence the service's write rates carry.
        // The SCHEDULE-GROUP read rate. Its published figure is not among the data
        // available here, so it carries the rate the recorded listing states for the other
        // schedule-group operation of this service, marked here rather than cited.
        scheduler_request_rate("GetScheduleGroup", 10.0).code("L-754C8BBA"),
        // The SCHEDULE-GROUP plane of the account, a count rather than a rate, published
        // at the figure and with the sentence the recorded listing states for it.
        quota("Number of schedule groups", 500.0)
            .code("L-A632CD40")
            .describe("Maximum number of schedule groups per region."),
        scheduler_adjustable_request_rate("UpdateSchedule", 1000.0).code("L-B7845AAE"),
        // The account's schedule plane: a count rather than a rate, so its sentence
        // carries the service's guidance about the one-time schedules that stay counted
        // and about how far the plane can be raised.
        quota("Number of schedules", 10_000_000.0)
            .code("L-EE5D6FF0")
            .describe(
                "The maximum number of schedules per region. This quota includes one-time \
                 schedules that have completed running. We recommend configuring your \
                 schedules to automatically delete after completion using the \
                 ActionAfterCompletion feature. This is adjustable to billions of schedules.",
            ),
        scheduler_adjustable_request_rate("GetSchedule", 1000.0).code("L-FB03E819"),
        // The INVOCATION rate of the service: a throttle on the schedules it runs rather
        // than on an API operation, so no API's call count meters it, and the service
        // names it for the transactions per second it states in its own name. The
        // recorded listing states the sentence it publishes under this code.
        quota("Invocations throttle limit in transactions per second", 1000.0)
            .code("L-F6D2596E")
            .period(1, "SECOND")
            .describe(SCHEDULER_INVOCATION_DESCRIPTION),
    ]
}
