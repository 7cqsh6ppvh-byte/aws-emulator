// SPDX-License-Identifier: CC0-1.0

//! The units a metric read may ask a resource type's metrics for, and the
//! refusal a `unit` outside them earns.
//!
//! A metric read carries the `unit` "for the metric data request", and "valid
//! units depend on the metric data being requested" — the modelled
//! `unit` documentation of every metric reader. The modelled `MetricUnit` enum
//! admits all 27 units to every one of those operations, so WHICH of them a read
//! of one resource type may name is the service's own rule rather than a
//! modelled constraint, and it is this module that owns it: the units that
//! resource type's metrics are PUBLISHED in, read off the metric catalog beside
//! the operation that serves the read.
//!
//! The refusal names that whole set, so a caller repairs the request from the
//! error alone instead of learning one rejected value at a time — the same shape
//! the statistics refusal of a bucket metric read takes.

/// Every member of the modelled `MetricUnit` enum, in the order the model
/// declares them.
///
/// Source: `smithy_query(query="shape",shape="MetricUnit")`. The DECLARATION
/// order is the one the service lists a unit set in, which is why the generated
/// `crate::ops::types::METRIC_UNIT_VALUES` — the same members, sorted for the
/// boundary walk — is not what orders a message here.
pub const METRIC_UNIT_DECLARATION_ORDER: &[&str] = &[
    "Seconds",
    "Microseconds",
    "Milliseconds",
    "Bytes",
    "Kilobytes",
    "Megabytes",
    "Gigabytes",
    "Terabytes",
    "Bits",
    "Kilobits",
    "Megabits",
    "Gigabits",
    "Terabits",
    "Percent",
    "Count",
    "Bytes/Second",
    "Kilobytes/Second",
    "Megabytes/Second",
    "Gigabytes/Second",
    "Terabytes/Second",
    "Bits/Second",
    "Kilobits/Second",
    "Megabits/Second",
    "Gigabits/Second",
    "Terabits/Second",
    "Count/Second",
    "None",
];

/// Where `unit` sits in [`METRIC_UNIT_DECLARATION_ORDER`], and past its end for a
/// unit the model does not declare — which keeps the ordering total whatever a
/// catalog holds.
fn declaration_index(unit: &str) -> usize {
    METRIC_UNIT_DECLARATION_ORDER
        .iter()
        .position(|declared| *declared == unit)
        .unwrap_or(METRIC_UNIT_DECLARATION_ORDER.len())
}

/// The units the metrics of one resource type are published in: each unit of
/// `catalog` once, in the order the model declares them.
///
/// `catalog` is a resource type's metric catalog — one row per metric, carrying
/// the "published unit" that metric's own documentation states — so this set is
/// derived from the catalog rather than written beside it, and a metric the
/// catalog gains widens the set it belongs to by itself.
pub fn published_metric_units<'a>(catalog: &[(&'a str, &'a str)]) -> Vec<&'a str> {
    let mut units: Vec<&'a str> = Vec::new();
    for (_, unit) in catalog {
        if !units.contains(unit) {
            units.push(unit);
        }
    }
    units.sort_by_key(|unit| declaration_index(unit));
    units
}

/// Every metric name `catalog` publishes, in the order it publishes them — the
/// set a read's `metricName` has to name one of, derived from the one catalog
/// that already holds each metric's published unit so a metric the catalog gains
/// widens the set by itself.
pub fn published_metric_names<'a>(catalog: &[(&'a str, &'a str)]) -> Vec<&'a str> {
    catalog.iter().map(|(name, _)| *name).collect()
}

/// The refusal a `requested` unit no metric of `catalog` is published in earns,
/// and `None` while it is one of them.
///
/// The fixed text is the service's, and the one variable part is the set of units
/// that resource type publishes ([`published_metric_units`]) — not the request's
/// own value, which the sentence never repeats.
///
/// A unit the set DOES hold describes a series the request may ask for, even when
/// the metric it names is published in another of them: what such a read is
/// answered with is the series owner's business (no sample was published in a unit
/// it was not measured in), not this refusal's.
pub fn invalid_unit_refusal(requested: &str, catalog: &[(&str, &str)]) -> Option<String> {
    let published = published_metric_units(catalog);
    (!published.contains(&requested)).then(|| {
        format!(
            "Invalid unit. Unit must be one of [{}].",
            published.join(", ")
        )
    })
}
