// SPDX-License-Identifier: CC0-1.0

//! Amazon CloudWatch Anomaly Detection's published default-quota catalog, under the
//! `cloudwatchpredictions` service code.

use super::*;

/// The `AWS/Usage` display name the anomaly-detection plane's resource counts are
/// published under, which is the `Service` dimension of this service's metered row: the
/// models are a CloudWatch resource, so CloudWatch is the name their counts are published
/// under rather than the `ServiceCode` the quota is listed by (see
/// [`super::aws_usage_metric`]).
const CLOUDWATCH_USAGE_SERVICE: &str = "CloudWatch";

/// Amazon CloudWatch Anomaly Detection's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `cloudwatchpredictions` service
/// code, which states the `QuotaCode` the quota is published under, its name, its limit,
/// its adjustability, and that its usage is published as an `AWS/Usage` `ResourceCount`
/// read at its maximum over a five-minute window.
///
/// The row is published under the `L-` code AWS mints for it. It is a count of the
/// anomaly-detection MODELS in use, so it is metered by that plane's resource count and
/// carries the window those counts are published over ([`QuotaRow::metric`]) rather than
/// a rate window of its own.
///
/// The `Resource` dimension CloudWatch publishes that count under is NOT among the data
/// available here, so the metric carries the dimensions that are — the service, the usage
/// class and the usage type — and publishes no `Resource` rather than a series name this
/// catalog would be guessing at, which a client would resolve to the wrong metric. The
/// sentence AWS words the quota with is not available here either, so the row publishes
/// none.
pub(in crate::state) fn cloudwatchpredictions_quotas() -> Vec<QuotaRow> {
    vec![quota("CloudWatch Anomaly Detection models", 500.0)
        .code("L-58896C49")
        .metric(usage_metric(
            CLOUDWATCH_USAGE_SERVICE,
            &[("Class", "None"), ("Type", "Resource")],
        ))]
}
