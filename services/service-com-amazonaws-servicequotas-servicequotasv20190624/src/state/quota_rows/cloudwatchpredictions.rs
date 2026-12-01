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

/// The `Resource` dimension CloudWatch publishes the anomaly-detection model count under:
/// the detector is the resource those counts are published per, so it is the dimension
/// value a client puts in the `AWS/Usage` query that reads this quota's usage.
const ANOMALY_DETECTOR_USAGE_RESOURCE: &str = "AnomalyDetector";

/// Amazon CloudWatch Anomaly Detection's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `cloudwatchpredictions` service
/// code, which states the `QuotaCode` the quota is published under, its name, its limit,
/// its adjustability, the sentence it is worded with, and that its usage is published as
/// an `AWS/Usage` `ResourceCount` of the detector resource read at its maximum over a
/// five-minute window.
///
/// The row is published under the `L-` code AWS mints for it. It is a count of the
/// anomaly-detection MODELS in use, so it is metered by that plane's resource count and
/// carries the window those counts are published over ([`QuotaRow::metric`]) rather than
/// a rate window of its own, and the metric carries the whole dimension set that count is
/// published under — the service, the usage class, the usage type and the resource — so a
/// client builds the usage query from the row alone.
pub(in crate::state) fn cloudwatchpredictions_quotas() -> Vec<QuotaRow> {
    vec![quota("CloudWatch Anomaly Detection models", 500.0)
        .code("L-58896C49")
        .metric(usage_metric(
            CLOUDWATCH_USAGE_SERVICE,
            &[
                ("Class", "None"),
                ("Resource", ANOMALY_DETECTOR_USAGE_RESOURCE),
                ("Type", "Resource"),
            ],
        ))
        .describe(
            "The maximum number of CloudWatch Anomaly Detection models allowed per AWS \
             account.",
        )]
}
