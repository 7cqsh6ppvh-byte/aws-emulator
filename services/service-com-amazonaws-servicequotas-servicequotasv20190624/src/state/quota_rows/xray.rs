// SPDX-License-Identifier: CC0-1.0

//! AWS X-Ray's published default-quota catalog.

use super::*;

/// AWS X-Ray's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `xray` service code (what `aws
/// service-quotas list-aws-default-service-quotas --service-code xray` reports, which is
/// the "AWS X-Ray endpoints and quotas" page of the AWS General Reference), and the
/// `QuotaCode`s that catalog is keyed on.
///
/// X-Ray publishes the sampling and grouping planes of the account beside the sizes and
/// retentions of the trace data it stores; none of its published rows is an API request
/// rate.
///
/// The recorded listing states the quota published under `L-8C0C998A` (the account's
/// custom sampling rules in the Region, 25), under `L-DB51D338` (the tags of one custom
/// sampling rule, 50, NOT adjustable), under `L-428FB8E0` (the dynamic upper limit on a
/// trace document, 500 Kilobytes, NOT adjustable), under `L-3B8EFF88` (the LOWER limit on
/// a trace document, 100 Kilobytes, NOT adjustable), under `L-C6B6F05D` (the annotations
/// indexed within one trace, with the sentence the service words it with), under
/// `L-E2DD2778` (the tags of one group, 50, NOT adjustable), under `L-E75A2BBF` (the
/// segments per second an account may send, 2600), under `L-D781C0FD` (the size of one
/// segment document), under `L-998BFF16` (the days X-Ray retains trace and service map
/// data, 30, NOT adjustable), under `L-7F259013` (the GROUPS of an account, 25, NOT
/// adjustable) and under `L-5DB17969` (the days during which recorded data may still be
/// updated at no additional cost, 7, NOT adjustable), beside the sentence that listing
/// carries for each of them. The `BatchGetTraces`, `PutTraceSegments`,
/// `GetTraceSummaries`, `PutTelemetryRecords`, `GetServiceGraph` and `GetSamplingRules`
/// rates this catalog used to key on those codes are NOT published here: no source
/// available here states AWS's code for them, so they are left to the default-quota-set
/// gap rather than served under another quota's code.
pub(in crate::state) fn xray_quotas() -> Vec<QuotaRow> {
    vec![
        // The LOWER of the two limits the service publishes on a trace document, which it
        // describes with the same sentence as the dynamic upper limit below.
        quota("Trace document size (lower limit)", 100.0)
            .code("L-3B8EFF88")
            .unit("Kilobytes")
            .fixed()
            .describe("The maximum size of a trace document."),
        quota("Trace document size (dynamic upper limit)", 500.0)
            .code("L-428FB8E0")
            .unit("Kilobytes")
            .fixed()
            .describe("The maximum size of a trace document."),
        // The period during which recorded data may still be updated at no additional
        // cost, which the service publishes in days, with the unit in the quota's own
        // name, as NOT adjustable.
        quota("Trace data modification period in days", 7.0)
            .code("L-5DB17969")
            .fixed()
            .describe(
                "The number of days to update recorded data at no additional cost.",
            ),
        // The GROUPS of an account, which the recorded listing publishes under this code
        // as NOT adjustable, described per ACCOUNT rather than per Region.
        quota("Groups in an account", 25.0)
            .code("L-7F259013")
            .fixed()
            .describe("The maximum number of groups per account."),
        quota("Custom sampling rules per region", 25.0)
            .code("L-8C0C998A")
            .describe("The maximum number of custom sampling rules per region."),
        // The retention of trace and service MAP data, which the service publishes in
        // days, with the unit in the quota's own name, as NOT adjustable.
        quota("Trace and service graph retention in days", 30.0)
            .code("L-998BFF16")
            .fixed()
            .describe("The number of days to retain trace and service map data."),
        quota("Indexed annotations per trace", 50.0)
            .code("L-C6B6F05D")
            .fixed()
            .describe(
                "The maximum number of annotations that can be indexed within a single \
                 trace.",
            ),
        quota("Segment document size", 64.0)
            .code("L-D781C0FD")
            .unit("Kilobytes")
            .fixed()
            .describe("The maximum size for segment documents."),
        quota("Tags per custom sampling rule", 50.0)
            .code("L-DB51D338")
            .fixed()
            .describe("The maximum number of tags per custom sampling rule."),
        quota("Tags per group", 50.0)
            .code("L-E2DD2778")
            .fixed()
            .describe("The maximum number of tags per group."),
        // The segments an account may send to X-Ray per second, which the service
        // publishes as a plain count rather than over a window of its own.
        quota("Segments per second", 2600.0)
            .code("L-E75A2BBF")
            .fixed()
            .describe(
                "The maximum number of segments per second you can send to X-Ray.",
            ),
    ]
}

