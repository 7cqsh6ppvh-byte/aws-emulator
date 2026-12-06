// SPDX-License-Identifier: CC0-1.0

//! Amazon GameLift Streams' published default-quota catalog.

use super::*;

/// The `AWS/Usage` display name Amazon GameLift Streams publishes its resource counts
/// under, which is the `Service` dimension of every metered quota of this service.
///
/// SOURCE: the `MetricDimensions` of the `UsageMetric` the recorded default-quota listing of
/// this service code carries on its capacity rows, which name the service as its two words
/// without the `Amazon` prefix. It is the dimension VALUE a client puts in the
/// `GetMetricData` query that reads the usage, so it is this string rather than the display
/// name the integrated-service inventory reports for the code.
const GAMELIFTSTREAMS_USAGE_SERVICE: &str = "GameLift Streams";

/// The `Resource` dimension of a per-location capacity plane: the series CloudWatch
/// publishes that stream class's count in that location under.
///
/// SOURCE: the recorded default-quota listing of this service code, whose per-location GPU
/// rows name the series as the stream class's own name followed by `GPU` and the location,
/// with each dash-separated part of the location in its published casing — the Region's
/// group in capitals and the direction capitalised (`Gen6nGPU-AP-South-1`,
/// `Gen5nGPU-EU-West-1`). Deriving it here is what keeps one construction of the series for
/// the whole class, so two rows of it cannot spell the same location two ways.
fn gpu_usage_series(stream_class: &str, location: &str) -> String {
    let parts: Vec<String> = location
        .split('-')
        .enumerate()
        .map(|(index, part)| {
            if index == 0 {
                return part.to_uppercase();
            }
            let mut characters = part.chars();
            match characters.next() {
                Some(first) => first.to_uppercase().collect::<String>() + characters.as_str(),
                None => String::new(),
            }
        })
        .collect();
    format!("{stream_class}GPU-{}", parts.join("-"))
}

/// One per-LOCATION GPU CAPACITY plane of this service: the GPUs of one stream class an
/// account may hold in one location.
///
/// Every member of such a row but the stream class's own name, the location and the limit is
/// the same across the class — counted, published as adjustable, metered by that location's
/// `AWS/Usage` `ResourceCount` under this service's display name and published over the
/// window those counts are reported on (the five minutes [`QuotaRow::metric`] fills in as
/// the row's `Period`) — so one constructor fills them and two rows of the class cannot
/// drift apart.
///
/// SOURCE: the recorded default-quota listing of this service code, which publishes the
/// capacity of two stream classes in two locations under exactly that name, window and
/// series. The sentence AWS publishes for the class is not among the data available here,
/// so a row of it carries none rather than one worded here.
fn gpu_capacity(code: &str, stream_class: &str, location: &str, gpus: f64) -> QuotaRow {
    quota(format!("{stream_class} GPUs, {location}"), gpus)
        .code(code)
        .metric(usage_metric(
            GAMELIFTSTREAMS_USAGE_SERVICE,
            &[
                ("Class", "None"),
                ("Resource", &gpu_usage_series(stream_class, location)),
                ("Type", "Resource"),
            ],
        ))
}

/// Amazon GameLift Streams' published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `gameliftstreams` service code, which
/// states the `QuotaCode` each per-location capacity plane is published under, the name AWS
/// words it with, its limit, its adjustability, the window it publishes and the `AWS/Usage`
/// series its usage is read from.
///
/// Every row is published under the `L-` code AWS mints for it. This service publishes one
/// row per stream class per location, and the ones under a code whose stream class and
/// location no source available here states are left to the default-quota-set gap rather
/// than published under a guessed fact, the way [`super::access_analyzer_quotas`] leaves the
/// rest of that service's catalog: a code identifies ONE quota, and a capacity row names the
/// location it is counted in, so a row this catalog cannot cite is not published at all.
pub(in crate::state) fn gameliftstreams_quotas() -> Vec<QuotaRow> {
    vec![
        gpu_capacity("L-71AE9182", "Gen6n", "ap-south-1", 0.0),
        gpu_capacity("L-9DE2CD9C", "Gen5n", "eu-west-1", 0.0),
    ]
}
